//! The window and its web views: one local UI web view (sidebar + covers) and one child web view per loaded service.
use crate::{
    hub::Hub,
    native, window_place,
    services::{self, SIGN_IN_HOSTS},
    types::Cookie,
};
use std::sync::{atomic::Ordering, Arc};
use tauri::{
    webview::{DownloadEvent, NewWindowResponse, PageLoadEvent, WebviewBuilder},
    window::WindowBuilder,
    LogicalPosition, LogicalSize, Manager, WebviewUrl, WindowEvent,
};

pub const SIDEBAR_W: f64 = 80.0;
const OFFSCREEN_X: f64 = -20000.0;

pub fn label(id: &str) -> String { format!("svc-{id}") }

/// `HUB_TEST_STORES=1`: the pages use separate, empty logins, so a test copy run next to the Huburt you use never touches its
/// sessions.
fn test_stores() -> bool { std::env::var("HUB_TEST_STORES").is_ok() }

pub fn ensure_window(hub: &Arc<Hub>) -> tauri::Window {
    if let Some(w) = hub.app.get_window("main") {
        return w;
    }
    let win = WindowBuilder::new(&hub.app, "main")
        .title("Huburt")
        .inner_size(1100.0, 760.0)
        .min_inner_size(520.0, 360.0)
        .center()
        .build()
        .expect("window");
    let place = hub.core.lock().unwrap().settings.window;
    window_place::restore(&win, place);
    let h = hub.clone();
    let w = win.clone();
    win.on_window_event(move |e| match e {
        WindowEvent::Resized(_) => { layout(&h); window_place::remember(&h, &w); }
        WindowEvent::Moved(_) => window_place::remember(&h, &w),
        WindowEvent::Focused(f) => {
            h.core.lock().unwrap().window_focused = *f;
        }
        WindowEvent::CloseRequested { api, .. } => {
            // The red cross hides the window; only Quit really quits
            api.prevent_close();
            hide_window(&h);
            first_close_hint(&h);
        }
        _ => {}
    });
    win
}

/// Everything below that touches a window or web view runs on the UI thread (see `ui_thread.rs`), never on the main thread:
/// on Windows, creating them in a synchronous command or event handler deadlocks the whole app. The public functions only
/// queue the work and return at once; the `_now` functions are what the UI thread runs.
fn on_ui(hub: &Arc<Hub>, name: &'static str, job: impl FnOnce(&Arc<Hub>) + Send + 'static) {
    let h = hub.clone();
    hub.ui.post(name, move || job(&h));
}

/// Window open: Huburt shows in the Dock. Window hidden: it lives only in the menu bar.
pub fn show_window(hub: &Arc<Hub>, pick_urgent: bool) { on_ui(hub, "show window", move |h| show_window_now(h, pick_urgent)); }

fn show_window_now(hub: &Arc<Hub>, pick_urgent: bool) {
    let was_visible = hub.core.lock().unwrap().window_visible;
    if pick_urgent && !was_visible {
        hub.select_most_urgent();
    }
    native::set_dock_icon_visible(&hub.app, true);
    let win = ensure_window(hub);
    crate::badge::apply(hub);   // the Dock icon was hidden with the window, and its badge with it
    let _ = win.show();
    let _ = win.unminimize();   // a minimised window (Windows taskbar) must be restored, not just shown
    let _ = win.set_focus();
    ensure_ui(hub, &win);
    hub.set_window_visible(true);
    layout(hub);
}

/// The first time the window is closed, say where Huburt went: someone new to it would otherwise think it quit, or wonder
/// why it's still in the menu bar / tray.
pub fn first_close_hint(hub: &Arc<Hub>) {
    let first = {
        let mut c = hub.core.lock().unwrap();
        let first = !c.settings.close_hint_shown;
        c.settings.close_hint_shown = true;
        first
    };
    if !first { return; }
    // Off the calling thread (often the main thread): writing the file and posting the banner needn't hold it up
    let hub = hub.clone();
    std::thread::spawn(move || {
        hub.save_settings();
        let body = if cfg!(target_os = "macos") {
            "It keeps checking for messages from the menu bar. Click its icon there to open it again, or choose Quit Huburt to stop it."
        } else {
            "It keeps checking for messages from the notification area, next to the clock. Click its icon to open it again, or right-click it and choose Quit Huburt."
        };
        crate::notify_info("Huburt is still running", body);
    });
}

pub fn hide_window(hub: &Arc<Hub>) { on_ui(hub, "hide window", hide_window_now); }

fn hide_window_now(hub: &Arc<Hub>) {
    if let Some(w) = hub.app.get_window("main") {
        let _ = w.hide();
    }
    native::set_dock_icon_visible(&hub.app, false);
    hub.set_window_visible(false);
    // Free the sidebar's and the cover's web views too: while hidden, only the pages that must stay alive use memory
    for local in ["ui", "cover"] {
        if let Some(wv) = hub.app.get_webview(local) {
            let _ = wv.close();
        }
    }
}

pub fn toggle_window(hub: &Arc<Hub>) {
    on_ui(hub, "toggle window", |h| {
        let (visible, focused) = { let c = h.core.lock().unwrap(); (c.window_visible, c.window_focused) };
        if visible && focused { hide_window_now(h) } else { show_window_now(h, true) }
    });
}

/// One of Hub's own pages (the sidebar, or the cover shown while a service isn't ready). Never overlaps a service's web
/// view, so nothing depends on which web view is stacked above which.
fn ensure_local(hub: &Arc<Hub>, win: &tauri::Window, label: &str) {
    if hub.app.get_webview(label).is_some() {
        return;
    }
    let _ = win.add_child(
        WebviewBuilder::new(label, WebviewUrl::App("index.html".into())),
        LogicalPosition::new(0.0, 0.0),
        LogicalSize::new(SIDEBAR_W, 700.0),
    );
}

fn ensure_ui(hub: &Arc<Hub>, win: &tauri::Window) { ensure_local(hub, win, "ui"); }

/// Queues a layout. Many requests in a row (dragging the window edge, a burst of page events) collapse into one.
pub fn layout(hub: &Arc<Hub>) {
    if hub.layout_pending.swap(true, Ordering::SeqCst) {
        return;
    }
    on_ui(hub, "layout", |h| {
        h.layout_pending.store(false, Ordering::SeqCst);
        layout_now(h);
    });
}

/// Puts every web view where it belongs. The sidebar takes the left strip. In the content area exactly one thing is
/// shown: the selected service's page once it has drawn (until then it renders off-screen, so it isn't throttled and
/// lays out properly), or otherwise the cover ("waking up", "can't reach", "turned off"). Other services are hidden.
fn layout_now(hub: &Arc<Hub>) {
    let Some(win) = hub.app.get_window("main") else { return };
    let Ok(size) = win.inner_size() else { return };
    let scale = win.scale_factor().unwrap_or(1.0);
    let (w, h) = (size.width as f64 / scale, size.height as f64 / scale);
    let (window_visible, selected, states) = {
        let c = hub.core.lock().unwrap();
        let st: Vec<(&'static str, bool, bool, bool)> = c.svcs.values().map(|s| (s.def.id, s.enabled, s.ready, s.error.is_some())).collect();
        (c.window_visible, c.selected.clone(), st)
    };
    if let Some(ui) = hub.app.get_webview("ui") {
        let _ = ui.set_position(LogicalPosition::new(0.0, 0.0));
        let _ = ui.set_size(LogicalSize::new(SIDEBAR_W, h));
    }
    let content = LogicalSize::new((w - SIDEBAR_W).max(1.0), h);
    let mut page_showing = false;
    for (id, enabled, ready, errored) in states {
        let Some(wv) = hub.app.get_webview(&label(id)) else { continue };
        if window_visible && selected == id && enabled && !errored {
            let _ = wv.set_position(LogicalPosition::new(if ready { SIDEBAR_W } else { OFFSCREEN_X }, 0.0));
            let _ = wv.set_size(content);
            let _ = wv.show();
            page_showing = ready;
        } else {
            let _ = wv.hide();
        }
    }
    if window_visible && !page_showing {
        ensure_local(hub, &win, "cover");
        if let Some(cover) = hub.app.get_webview("cover") {
            let _ = cover.set_position(LogicalPosition::new(SIDEBAR_W, 0.0));
            let _ = cover.set_size(content);
            let _ = cover.show();
        }
    } else if let Some(cover) = hub.app.get_webview("cover") {
        let _ = cover.close();
    }
}

/// Clicks on links to other sites open in the default browser (like the Swift app's `linkActivated` handling).
/// The decision mirrors `Service::stays_in_app`: sign-in providers stay in the app only on a sign-in screen.
fn link_guard_js(def: &services::Service) -> String {
    let service_hosts: Vec<&str> = def.hosts.iter().chain(SIGN_IN_HOSTS.iter()).copied().collect();
    let (service_hosts, app_hosts) = (serde_json::to_string(&service_hosts).unwrap(), serde_json::to_string(def.app_hosts).unwrap());
    let on_app = def.app_page_js;
    format!(
        r#"(function () {{
  var serviceHosts = {service_hosts}, appHosts = {app_hosts};
  function matches(h, list) {{ h = (h || '').toLowerCase(); return list.some(function (d) {{ return h === d || h.endsWith('.' + d); }}); }}
  function onApp() {{ try {{ return {on_app}; }} catch (_) {{ return false; }} }}
  function internal(h) {{ return onApp() ? matches(h, appHosts) : matches(h, serviceHosts); }}
  function handle(e) {{
    var a = e.target && e.target.closest ? e.target.closest('a[href]') : null;
    if (!a) return;
    var u; try {{ u = new URL(a.href, location.href); }} catch (_) {{ return; }}
    if (u.protocol !== 'http:' && u.protocol !== 'https:') return;
    if (internal(u.hostname)) return;
    e.preventDefault(); e.stopPropagation();
    try {{ window.__TAURI_INTERNALS__.invoke('open_external', {{ url: u.href }}); }} catch (_) {{}}
  }}
  document.addEventListener('click', handle, true);
  document.addEventListener('auxclick', handle, true);
}})();"#
    )
}

pub fn create_service(hub: &Arc<Hub>, id: &'static str, background: bool) { on_ui(hub, "create service", move |h| create_service_now(h, id, background)); }

fn create_service_now(hub: &Arc<Hub>, id: &'static str, background: bool) {
    let Some(def) = services::service(id) else { return };
    // A background load was approved a moment ago, under the core lock; this job runs later. If the service was found signed out
    // (or turned off) in between, don't create the page, and say it isn't loading after all.
    if !hub.core.lock().unwrap().confirm_load(id, background) {
        hub.emit_state();
        layout(hub);
        return;
    }
    let win = ensure_window(hub);
    let lbl = label(id);
    if hub.app.get_webview(&lbl).is_some() {
        return;
    }
    let url: tauri::Url = if background { def.background_url.unwrap_or(def.url) } else { def.url }.parse().unwrap();
    let mut b = WebviewBuilder::new(&lbl, WebviewUrl::External(url));
    // Each service keeps its own login, separate from the others
    #[cfg(target_os = "macos")]
    {
        b = b.data_store_identifier(if test_stores() { services::test_store(def.store) } else { def.store });
    }
    #[cfg(not(target_os = "macos"))]
    {
        if let Ok(dir) = hub.app.path().app_data_dir() {
            b = b.data_directory(dir.join(if test_stores() { "stores-test" } else { "stores" }).join(def.profile));
        }
    }
    if let Some(ua) = (def.user_agent)() {
        b = b.user_agent(&ua);
    }
    // Tauri's own file-drop handler swallows files dragged in from Explorer / Finder (it reports "handled" on both Windows and
    // macOS), so the page (Slack, Gmail, WhatsApp) never sees the drop and attaching by drag-and-drop silently does nothing.
    // Turning it off hands drops to the page itself. (The Hubert UI page doesn't take file drops, so only service pages need it.)
    b = b.disable_drag_drop_handler();
    b = b.initialization_script_for_all_frames(services::notification_shim_js(id));
    b = b.initialization_script(link_guard_js(def));
    #[cfg(not(target_os = "macos"))]
    {
        b = b.initialization_script(services::shortcuts_js());
    }
    // Windows has these built in (WebView2's own find bar, and the mouse's back and forward buttons)
    #[cfg(target_os = "macos")]
    {
        b = b.initialization_script(services::find_bar_js());
        b = b.initialization_script(services::mouse_history_js());
    }
    if let Some(js) = def.start_js {
        b = b.initialization_script(js);
    }
    if background {
        if let Some(js) = def.background_start_js { b = b.initialization_script(js); }
    }
    if def.darken_with_filter {
        b = b.initialization_script(services::dark_filter_js(def.native_dark_class));
    }
    let h = hub.clone();
    b = b.on_page_load(move |_wv, p| match p.event() {
        PageLoadEvent::Started => h.page_started(id),
        PageLoadEvent::Finished => h.page_finished(id),
    });
    let h = hub.clone();
    b = b.on_document_title_changed(move |_wv, title| h.page_title(id, &title));
    // A video call opens in the browser however the page gets there (a link, a button that sets the address, a redirect)
    b = b.on_navigation(|url| {
        if url.host_str().is_some_and(services::is_call) {
            crate::log("call link opened in the browser");
            native::open_url(url.as_str());
            return false;
        }
        true
    });
    let h = hub.clone();
    b = b.on_new_window(move |url, _| {
        // window.open / target=_blank: stay in the app for the service itself and sign-in providers, otherwise the browser
        let current = h.app.get_webview(&label(id)).and_then(|wv| wv.url().ok());
        let internal = match url.host_str() {
            Some(host) => def.stays_in_app(host, current.as_ref().and_then(|u| u.host_str().map(|h| (h, u.path())))),
            None => true,
        };
        crate::log(&format!("{id} new window internal={internal}"));
        if internal { h.navigate(id, url.as_str()); } else { crate::native::open_url(url.as_str()); }
        NewWindowResponse::Deny
    });
    let (h, in_flight) = (hub.clone(), crate::downloads::InFlight::shared());
    b = b.on_download(move |_wv, event| {
        // Downloads go to the Downloads folder (or the one chosen in the menu), and say when they're done
        match event {
            DownloadEvent::Requested { url, destination } => in_flight.requested(&h, url.as_str(), destination),
            DownloadEvent::Finished { url, path, success } => in_flight.finished(url.as_str(), path, success),
            _ => {}
        }
        true
    });
    let zoom = crate::page_tools::zoom_of(hub, id);
    if let Ok(wv) = win.add_child(b, LogicalPosition::new(OFFSCREEN_X, 0.0), LogicalSize::new(800.0, 700.0)) {
        if (zoom - 1.0).abs() > 0.001 {
            let _ = wv.set_zoom(zoom);
        }
    }
    native::patch_key_handling();   // needs Tauri's web view classes, which exist once the first page has been created
    // Creating the page can't be done while holding the core lock (it waits for the main thread), so a sign-out or turning the
    // service off can still slip in during it. Ask again now: if the page is no longer wanted, close it straight away, so such a
    // race leaves nothing behind.
    if !hub.core.lock().unwrap().confirm_load(id, background) {
        if let Some(wv) = hub.app.get_webview(&label(id)) {
            let _ = wv.close();
        }
        hub.emit_state();
        layout(hub);
    }
}

/// Closes a service's page. Unless `force`, the close is skipped if the service has been wanted loaded again since the decision
/// to close it (see `Core::close_wanted`); `force` is for replacing a page that failed to load, which must really go.
pub fn close_service(hub: &Arc<Hub>, id: &str, force: bool) {
    let id = id.to_string();
    on_ui(hub, "close service", move |h| {
        if !h.core.lock().unwrap().close_wanted(&id, force) {
            return;
        }
        if let Some(wv) = h.app.get_webview(&label(&id)) {
            let _ = wv.close();
        }
    });
}

pub fn eval(hub: &Arc<Hub>, id: &str, js: &str) {
    let (id, js) = (id.to_string(), js.to_string());
    on_ui(hub, "run script", move |h| {
        if let Some(wv) = h.app.get_webview(&label(&id)) {
            let _ = wv.eval(&js);
        }
    });
}

/// Gives a service's page the keyboard, then runs `js` in it (the find bar needs both: the page's own focus is no use while
/// the sidebar has the keyboard).
pub fn focus_and_eval(hub: &Arc<Hub>, id: &str, js: &str) {
    let (id, js) = (id.to_string(), js.to_string());
    on_ui(hub, "focus page", move |h| {
        if let Some(wv) = h.app.get_webview(&label(&id)) {
            let _ = wv.set_focus();
            let _ = wv.eval(&js);
        }
    });
}

pub fn set_zoom(hub: &Arc<Hub>, id: &str, zoom: f64) {
    let id = id.to_string();
    on_ui(hub, "zoom", move |h| {
        if let Some(wv) = h.app.get_webview(&label(&id)) {
            let _ = wv.set_zoom(zoom);
        }
    });
}

/// Calls `f` with the address the service's page is showing (None if it isn't loaded). `f` runs on the UI thread.
pub fn with_page_url(hub: &Arc<Hub>, id: &str, f: impl FnOnce(Option<String>) + Send + 'static) {
    let id = id.to_string();
    on_ui(hub, "page address", move |h| {
        let url = h.app.get_webview(&label(&id)).and_then(|wv| wv.url().ok()).map(|u| u.to_string());
        f(url);
    });
}

pub fn reload(hub: &Arc<Hub>, id: &str) {
    let id = id.to_string();
    on_ui(hub, "reload", move |h| {
        if let Some(wv) = h.app.get_webview(&label(&id)) {
            let _ = wv.reload();
        }
    });
}

pub fn navigate(hub: &Arc<Hub>, id: &str, url: &str) {
    let (id, url) = (id.to_string(), url.to_string());
    on_ui(hub, "navigate", move |h| {
        if let (Some(wv), Ok(u)) = (h.app.get_webview(&label(&id)), url.parse::<tauri::Url>()) {
            let _ = wv.navigate(u);
        }
    });
}

/// The service's saved cookies: the whole store, because `cookies_for_url` only returns cookies set for that exact host and
/// misses the domain-wide login cookies. Needs the page's web view, so only works while it's loaded. Never call this on the
/// main thread (on Windows that deadlocks); the callers are worker threads.
pub fn cookies(hub: &Arc<Hub>, id: &str) -> Vec<Cookie> {
    let (Some(wv), Some(def)) = (hub.app.get_webview(&label(id)), services::service(id)) else { return vec![] };
    let host = def.url.parse::<tauri::Url>().ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default();
    let Ok(all) = wv.cookies() else { return vec![] };
    if std::env::var("HUB_DEBUG_COOKIES").is_ok() {
        crate::log(&format!("DEBUG {id}: {} cookies in the store", all.len()));
    }
    all.iter().map(|c| Cookie::from_parts(c.name(), c.value(), c.domain(), &host)).collect()
}
