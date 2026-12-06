//! The services Hub hosts, and the JavaScript injected into their pages.
use regex::Regex;

/// Slack blocks Safari/WebKit's own identity with "Please update your browser"; it accepts Chrome's.
/// (macOS only: on Windows the web view is Edge-based, and its own identity is already accepted by every service.)
#[cfg(target_os = "macos")]
pub const CHROME_UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/157.0.0.0 Safari/537.36";

/// What a real Safari sends. WebKit's own default has no "Version/x Safari/605.1.15" part, and Gmail answers that with "This
/// browser version is no longer supported", so Gmail and WhatsApp are told they are talking to Safari.
#[cfg(any(target_os = "macos", test))]
fn safari_ua_for(version: &str) -> String {
    format!("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/{version} Safari/605.1.15")
}

/// A Safari version number ("27.2") from whatever was read from Safari's Info.plist, or None if it doesn't look like one.
#[cfg(any(target_os = "macos", test))]
fn clean_safari_version(raw: &str) -> Option<String> {
    let v = raw.trim();
    let ok = !v.is_empty() && v.len() <= 10 && v.chars().all(|c| c.is_ascii_digit() || c == '.') && v.chars().next().is_some_and(|c| c.is_ascii_digit());
    ok.then(|| v.to_string())
}

/// The installed Safari's version, read once. Presenting the Mac's own current Safari keeps this correct through macOS
/// updates, where a number written into the code would go stale. Falls back to a recent one if Safari can't be read.
#[cfg(target_os = "macos")]
fn safari_ua() -> String {
    static UA: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    UA.get_or_init(|| {
        let read = std::process::Command::new("/usr/bin/plutil")
            .args(["-extract", "CFBundleShortVersionString", "raw", "-o", "-", "/Applications/Safari.app/Contents/Info.plist"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| clean_safari_version(&String::from_utf8_lossy(&o.stdout)));
        safari_ua_for(&read.unwrap_or_else(|| "26.0".to_string()))
    })
    .clone()
}

#[cfg(target_os = "macos")]
fn ua_safari() -> Option<String> { Some(safari_ua()) }
#[cfg(not(target_os = "macos"))]
fn ua_safari() -> Option<String> { None }
#[cfg(target_os = "macos")]
fn ua_chrome() -> Option<String> { Some(CHROME_UA.to_string()) }
#[cfg(not(target_os = "macos"))]
fn ua_chrome() -> Option<String> { None }

/// Video calls: always opened in the browser (where the camera, microphone and screen sharing are set up), never in Huburt,
/// even when the link is on a host that would otherwise stay inside (Meet is on google.com).
pub const CALL_HOSTS: &[&str] = &["meet.google.com", "zoom.us", "zoom.com", "teams.microsoft.com", "teams.live.com", "webex.com", "whereby.com"];

/// Hosts that always stay inside Hub (single sign-on providers), on top of each service's own hosts.
pub const SIGN_IN_HOSTS: &[&str] = &[
    "google.com", "gstatic.com", "microsoft.com", "microsoftonline.com", "live.com", "okta.com", "oktapreview.com",
    "apple.com", "github.com", "auth0.com", "onelogin.com", "duosecurity.com", "slack.com", "slack-edge.com",
];

pub struct SleepCycle {
    pub interval: u64,
    pub awake_for: u64,
}

pub struct Service {
    pub id: &'static str,
    pub name: &'static str,
    pub icon: &'static str,
    pub url: &'static str,
    /// Loaded instead of `url` when the page is opened out of sight (Calendar's day view, which its reminders read: it always
    /// shows today, even when weekends are hidden).
    pub background_url: Option<&'static str>,
    /// Extra JavaScript run as the page starts, only when it is opened out of sight (see `calendar::AWAKE_JS`).
    pub background_start_js: Option<&'static str>,
    /// Links to these stay in the app; everything else opens in the browser.
    pub hosts: &'static [&'static str],
    /// Fixed, so each service keeps its own login across launches (macOS 14+ persistent data store).
    pub store: [u8; 16],
    /// The Windows profile folder (under `stores\`). Services that share a login (Gmail and Calendar are one Google account)
    /// share a folder here and a `store` on macOS.
    pub profile: &'static str,
    /// What the page is told its browser is (None: the web view's own identity). A function, because the right Safari version
    /// is read from the Mac when it is needed.
    pub user_agent: fn() -> Option<String>,
    /// Page is only loaded while you look at it; a poller (or sleep cycle) keeps the badge fresh.
    pub lazy: bool,
    pub has_poller: bool,
    /// Nothing to check in the background (no unread count): the page is loaded while you look at it and unloaded after.
    pub page_only: bool,
    /// Keep polling (and prefer its count over the page title) even while the page is open.
    pub poll_while_loaded: bool,
    pub poll_interval: u64,
    pub unread_wording: &'static str,
    /// For services with no cheap poller: while unloaded, wake the page every `interval` seconds for `awake_for` seconds.
    pub sleep_cycle: Option<SleepCycle>,
    /// JavaScript expression true once the page has connected and shown its content (a wake can then finish early).
    pub wake_ready_js: Option<&'static str>,
    /// JavaScript expression: true when showing a sign-in screen, false when signed in, null when unsure.
    pub logged_out_js: Option<&'static str>,
    /// Sites without a dark theme following the system: darken with a colour filter in dark mode.
    pub darken_with_filter: bool,
    /// A class the site puts on <body> when already dark (no filter then).
    pub native_dark_class: Option<&'static str>,
    /// JavaScript expression true once the page has drawn its real content.
    pub rendered_js: Option<&'static str>,
    /// Extra JavaScript run as each page of the service starts (see `CALENDAR_SIGN_IN_JS`).
    pub start_js: Option<&'static str>,
    /// While the signed-in app itself is showing (`is_app_page`), only these hosts stay in Hub; every other link opens in
    /// the browser, even sign-in providers (those are only needed on a sign-in screen).
    pub app_hosts: &'static [&'static str],
    pub is_app_page: fn(host: &str, path: &str) -> bool,
    /// The same test as `is_app_page`, as a JavaScript expression over `location` (the link guard runs in the page).
    pub app_page_js: &'static str,
    pub title_parser: fn(&str) -> u32,
}

fn host_matches(host: &str, domains: &[&str]) -> bool {
    domains.iter().any(|d| host == *d || host.ends_with(&format!(".{d}")))
}

/// A video call link (see `CALL_HOSTS`).
pub fn is_call(host: &str) -> bool { host_matches(&host.to_lowercase(), CALL_HOSTS) }

impl Service {
    /// Should a link to `host`, followed from the page at `current` (host, path), stay inside Hub?
    /// On a sign-in screen the service's own sites and sign-in providers stay; once you're in the app itself, only the
    /// app's own sites do, so a GitHub link posted in a Slack message opens in the browser.
    pub fn stays_in_app(&self, host: &str, current: Option<(&str, &str)>) -> bool {
        let host = host.to_lowercase();
        if is_call(&host) { return false; }
        if let Some((ch, cp)) = current {
            if (self.is_app_page)(ch, cp) {
                return host_matches(&host, self.app_hosts);
            }
        }
        host_matches(&host, self.hosts) || host_matches(&host, SIGN_IN_HOSTS)
    }
}

fn first_number(title: &str, pattern: &str) -> u32 {
    Regex::new(pattern).ok().and_then(|re| re.captures(title)).and_then(|c| c.get(1)).and_then(|m| m.as_str().parse().ok()).unwrap_or(0)
}

fn slack_title(title: &str) -> u32 {
    let n = first_number(title, r"[\(\[](\d+)[\)\]]");
    if n > 0 {
        return n;
    }
    // Slack marks unread with a leading "*" and mentions with "!"
    if title.starts_with('*') || title.starts_with('!') { 1 } else { 0 }
}
fn gmail_title(title: &str) -> u32 { first_number(title, r"\((\d+)\)") }
fn whatsapp_title(title: &str) -> u32 { first_number(title, r"^\((\d+)\)") }

const fn store(last: u8) -> [u8; 16] {
    [0x6F, 0x1B, 0x0A, 0x10, 0, 0, 0x40, 0, 0x80, 0, 0, 0, 0, 0, 1, last]
}

/// A service's store for a test copy (`HUB_TEST_STORES`): a different identifier, so different logins.
#[cfg(any(target_os = "macos", test))]
pub fn test_store(mut id: [u8; 16]) -> [u8; 16] {
    id[14] = 0x7E;
    id
}

/// Signed out, Calendar sends you to a Google Workspace sales page, which is no use to someone who just wants to sign in:
/// go to Google's sign-in instead, which comes back to Calendar (and passes straight through if you're signed in after all).
const CALENDAR_SIGN_IN_JS: &str = "if (location.hostname === 'workspace.google.com' && window.top === window) { location.replace('https://accounts.google.com/ServiceLogin?service=cl&passive=true&continue=' + encodeURIComponent('https://calendar.google.com/calendar/u/0/r')); }";

pub static SERVICES: &[Service] = &[
    Service {
        id: "slack", name: "Slack", icon: "slack",
        url: "https://app.slack.com/client",
        background_url: None,
        background_start_js: None,
        hosts: &["slack.com", "slack-edge.com"],
        store: store(2), profile: "slack", user_agent: ua_chrome,
        lazy: true, page_only: false, has_poller: true, poll_while_loaded: true, poll_interval: 30,
        unread_wording: "DMs/mentions",
        sleep_cycle: None, wake_ready_js: None, logged_out_js: None,
        darken_with_filter: false, native_dark_class: None,
        rendered_js: Some("!!document.querySelector('.ql-editor, [data-qa=\"message_input\"], .p-workspace-layout')"),
        app_hosts: &["slack.com"],
        is_app_page: |h, p| h == "app.slack.com" && p.starts_with("/client"),
        app_page_js: "location.hostname === 'app.slack.com' && location.pathname.indexOf('/client') === 0",
        start_js: None,
        title_parser: slack_title,
    },
    Service {
        id: "gmail", name: "Gmail", icon: "gmail",
        url: "https://mail.google.com/mail/u/0/",
        background_url: None,
        background_start_js: None,
        hosts: &["google.com", "gstatic.com", "googleusercontent.com"],
        store: store(1), profile: "gmail", user_agent: ua_safari,
        lazy: true, page_only: false, has_poller: true, poll_while_loaded: true, poll_interval: 60,
        unread_wording: "unread emails",
        sleep_cycle: None, wake_ready_js: None, logged_out_js: None,
        darken_with_filter: true, native_dark_class: None,
        rendered_js: Some("document.querySelectorAll('tr.zA').length > 0 || !!document.querySelector('.T-I.T-I-KE')"),
        app_hosts: &["mail.google.com"],
        is_app_page: |h, _| h == "mail.google.com",
        app_page_js: "location.hostname === 'mail.google.com'",
        start_js: None,
        title_parser: gmail_title,
    },
    Service {
        id: "whatsapp", name: "WhatsApp", icon: "whatsapp",
        url: "https://web.whatsapp.com",
        background_url: None,
        background_start_js: None,
        hosts: &["whatsapp.com", "whatsapp.net"],
        store: store(3), profile: "whatsapp", user_agent: ua_safari,
        lazy: true, page_only: false, has_poller: false, poll_while_loaded: false, poll_interval: 60,
        unread_wording: "unread chats",
        sleep_cycle: Some(SleepCycle { interval: 300, awake_for: 45 }),
        wake_ready_js: Some("!!document.querySelector('#pane-side')"),
        logged_out_js: Some("(function(){ if (document.querySelector('#pane-side')) return false; if (document.querySelector('canvas[aria-label*=\"QR\" i], div[data-ref]')) return true; return null; })()"),
        darken_with_filter: true, native_dark_class: Some("dark"),
        rendered_js: Some("!!document.querySelector('#pane-side, div[data-ref]')"),
        app_hosts: &["whatsapp.com", "whatsapp.net"],
        is_app_page: |_, _| true,
        app_page_js: "true",
        start_js: None,
        title_parser: whatsapp_title,
    },
    Service {
        // The same Google login as Gmail (same store / profile), so signing in to one signs in to both
        id: "calendar", name: "Calendar", icon: "calendar",
        url: "https://calendar.google.com/calendar/u/0/r",
        background_url: Some("https://calendar.google.com/calendar/u/0/r/day"),
        background_start_js: Some(crate::calendar::AWAKE_JS),
        hosts: &["google.com", "gstatic.com", "googleusercontent.com"],
        store: store(1), profile: "gmail", user_agent: ua_safari,
        lazy: true, page_only: true, has_poller: false, poll_while_loaded: false, poll_interval: 60,
        unread_wording: "events",
        // Every half hour it opens out of sight to read the meetings coming up (calendar.rs), then closes again
        sleep_cycle: Some(SleepCycle { interval: 1800, awake_for: 60 }),
        wake_ready_js: Some("location.hostname === 'calendar.google.com' && !!document.querySelector('[data-datekey]')"),
        logged_out_js: Some("location.hostname !== 'calendar.google.com'"),
        // Calendar has its own dark theme, which follows the system
        darken_with_filter: false, native_dark_class: None,
        rendered_js: Some("location.hostname !== 'calendar.google.com' || !!document.querySelector('[data-eventchip], [role=\"grid\"], [role=\"main\"] [data-datekey]')"),
        app_hosts: &["calendar.google.com"],
        is_app_page: |h, _| h == "calendar.google.com",
        app_page_js: "location.hostname === 'calendar.google.com'",
        start_js: Some(CALENDAR_SIGN_IN_JS),
        title_parser: |_| 0,
    },
];

pub fn service(id: &str) -> Option<&'static Service> { SERVICES.iter().find(|s| s.id == id) }

// MARK: injected JavaScript

/// Darkens a light-only site when the system is in dark mode: invert the page, then flip images and video back.
/// The page and the flip-back must use the identical filter (invert(1) hue-rotate(180deg) is its own inverse); a softer
/// page invert such as 0.92 leaves images with a negative-looking cast. Follows the system setting live because it's a CSS
/// media query. Sites with their own dark theme add a class to <body>; the filter then steps aside entirely (page AND
/// images) so nothing is inverted with nothing to undo it.
pub fn dark_filter_js(native_dark_class: Option<&str>) -> String {
    let target = native_dark_class.map(|c| format!("html:has(body:not(.{c}))")).unwrap_or_else(|| "html".into());
    let media = ["img", "picture", "video", "canvas", "svg image", "[style*=\\\"background-image\\\"]", "[data-hub-overlay]"]
        .iter().map(|s| format!("{target} {s}")).collect::<Vec<_>>().join(", ");
    format!(
        r#"(function () {{
  var css = '@media (prefers-color-scheme: dark) {{' +
    '{target} {{ background: #fff !important; filter: invert(1) hue-rotate(180deg); }}' +
    '{media} {{ filter: invert(1) hue-rotate(180deg); }}' +
    '}}';
  function add() {{
    if (window.__hubDark) return;
    window.__hubDark = true;
    try {{
      var sheet = new CSSStyleSheet(); sheet.replaceSync(css);
      document.adoptedStyleSheets = document.adoptedStyleSheets.concat([sheet]);
    }} catch (e) {{
      var st = document.createElement('style'); st.textContent = css;
      (document.head || document.documentElement).appendChild(st);
    }}
  }}
  add();
  document.addEventListener('DOMContentLoaded', function () {{ window.__hubDark = false; add(); }});
}})();"#
    )
}

/// Replaces the page's Notification API so web notifications become Hub banners.
pub fn notification_shim_js(service_id: &str) -> String {
    format!(
        r#"(function () {{
  function N(title, opts) {{
    try {{ window.__TAURI_INTERNALS__.invoke('page_notify', {{ service: '{service_id}', title: String(title), body: (opts && opts.body) ? String(opts.body) : '' }}); }} catch (e) {{}}
  }}
  N.prototype.close = function () {{}};
  N.prototype.addEventListener = function () {{}};
  N.requestPermission = function (cb) {{ if (cb) cb('granted'); return Promise.resolve('granted'); }};
  Object.defineProperty(N, 'permission', {{ get: function () {{ return 'granted'; }} }});
  window.Notification = N;
}})();"#
    )
}

/// Ctrl+1..9 (switch service), Ctrl+Tab / Ctrl+Shift+Tab (next / previous service), Ctrl+R (reload), Ctrl+W / Ctrl+H (hide
/// to the tray), Ctrl+plus / minus / 0 and Ctrl+mouse wheel (zoom). Injected into service pages where there is no app menu to
/// own these shortcuts (Windows).
#[cfg(any(not(target_os = "macos"), test))]
pub fn shortcuts_js() -> &'static str {
    r#"(function () {
  function send(kind, n) { try { window.__TAURI_INTERNALS__.invoke('shortcut', { kind: kind, n: n === undefined ? null : n }); } catch (_) {} }
  function take(e) { e.preventDefault(); e.stopPropagation(); }
  window.addEventListener('keydown', function (e) {
    if (!e.ctrlKey || e.metaKey || e.altKey) return;
    var k = e.key.toLowerCase();
    if (k === 'tab') { take(e); send('step', e.shiftKey ? -1 : 1); return; }
    if (e.key === '+' || k === '=') { take(e); send('zoom', 1); return; }
    if (e.shiftKey) return;
    if (/^[1-9]$/.test(k)) { take(e); send('select', Number(k)); }
    else if (k === 'r') { take(e); send('reload'); }
    else if (k === 'w' || k === 'h') { take(e); send('hide'); }
    else if (k === '-') { take(e); send('zoom', -1); }
    else if (k === '0') { take(e); send('zoom', 0); }
  }, true);
  var lastWheel = 0;
  window.addEventListener('wheel', function (e) {
    if (!e.ctrlKey || e.deltaY === 0) return;
    e.preventDefault();
    var now = Date.now();
    if (now - lastWheel < 120) return;   // one step per notch, however fast the wheel spins
    lastWheel = now;
    send('zoom', e.deltaY < 0 ? 1 : -1);
  }, { capture: true, passive: false });
})();"#
}

/// The mouse's back and forward buttons (macOS: WebKit doesn't act on them by itself).
#[cfg(any(target_os = "macos", test))]
pub fn mouse_history_js() -> &'static str {
    r#"(function () {
  window.addEventListener('mouseup', function (e) {
    if (e.button === 3) { e.preventDefault(); history.back(); }
    else if (e.button === 4) { e.preventDefault(); history.forward(); }
  }, true);
})();"#
}

/// The find bar (macOS; Windows has WebView2's own). Opened from the app menu (Cmd+F, Cmd+G, Cmd+Shift+G), which calls
/// `window.__hubFind.open() / next() / prev()`. It highlights every match and says "3 of 17", without moving the page's
/// selection or focus. Its keys are kept from the page's own shortcuts (Slack and Gmail have many) by a listener registered
/// before any of the page's, which stops them going further; typing still works because that is the key's default action.
#[cfg(any(target_os = "macos", test))]
pub fn find_bar_js() -> &'static str {
    r#"(function () {
  if (window.top !== window) return;
  var host = null, input = null, count = null, matches = [], current = -1, timer = 0;
  var hasHighlights = typeof Highlight === 'function' && window.CSS && CSS.highlights;
  // One pair of highlights, registered once and changed in place: WebKit doesn't repaint text whose highlight was replaced by
  // a new object in the registry, which left old matches painted after a new search.
  var hlAll = null, hlCurrent = null;
  function highlights() {
    if (!hlAll) { hlAll = new Highlight(); hlCurrent = new Highlight(); CSS.highlights.set('hub-find', hlAll); CSS.highlights.set('hub-find-current', hlCurrent); }
  }
  var css = '::highlight(hub-find){background:#ffe56b;color:#000}::highlight(hub-find-current){background:#ff9a3c;color:#000}';
  function addPageStyle() {
    if (window.__hubFindStyle) return;
    window.__hubFindStyle = true;
    try { var s = new CSSStyleSheet(); s.replaceSync(css); document.adoptedStyleSheets = document.adoptedStyleSheets.concat([s]); } catch (_) {}
  }
  function build() {
    host = document.createElement('div');
    host.setAttribute('data-hub-overlay', 'find');
    host.style.cssText = 'all:initial;position:fixed;top:10px;right:16px;z-index:2147483647;';
    var root = host.attachShadow({ mode: 'open' });
    root.innerHTML = '<style>' +
      ':host{color-scheme:light dark}' +
      '.bar{display:flex;align-items:center;gap:6px;padding:6px 6px 6px 10px;border-radius:10px;font:13px -apple-system,system-ui,sans-serif;' +
      'background:rgba(250,250,250,.97);color:#1d1d1f;box-shadow:0 4px 18px rgba(0,0,0,.18),0 0 0 .5px rgba(0,0,0,.18)}' +
      '@media (prefers-color-scheme:dark){.bar{background:rgba(44,44,46,.97);color:#f5f5f7;box-shadow:0 4px 18px rgba(0,0,0,.5),0 0 0 .5px rgba(255,255,255,.15)}}' +
      'input{width:190px;font:inherit;padding:4px 8px;border-radius:6px;border:1px solid rgba(127,127,127,.45);background:transparent;color:inherit;outline:none}' +
      'input:focus{border-color:#0a84ff;box-shadow:0 0 0 3px rgba(10,132,255,.25)}' +
      '.count{min-width:64px;text-align:right;opacity:.7;font-variant-numeric:tabular-nums}.count.none{color:#ff453a;opacity:1}' +
      'button{font:inherit;border:0;background:transparent;color:inherit;width:26px;height:26px;border-radius:6px;cursor:default;display:grid;place-items:center;padding:0}' +
      'button:hover{background:rgba(127,127,127,.2)}</style>' +
      '<div class="bar" role="search"><input type="text" placeholder="Find on this page" aria-label="Find on this page" spellcheck="false">' +
      '<span class="count" aria-live="polite"></span>' +
      '<button type="button" data-a="prev" title="Previous match (Shift+Return)" aria-label="Previous match"><svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="m6 15 6-6 6 6"/></svg></button>' +
      '<button type="button" data-a="next" title="Next match (Return)" aria-label="Next match"><svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="m6 9 6 6 6-6"/></svg></button>' +
      '<button type="button" data-a="close" title="Close (Esc)" aria-label="Close"><svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="M6 6l12 12M18 6 6 18"/></svg></button></div>';
    input = root.querySelector('input');
    count = root.querySelector('.count');
    root.addEventListener('click', function (e) {
      var a = e.target.closest && e.target.closest('button') && e.target.closest('button').dataset.a;
      if (a === 'next') next(); else if (a === 'prev') prev(); else if (a === 'close') close();
    });
    (document.body || document.documentElement).appendChild(host);
  }
  function fromBar(e) { return host && e.composedPath && e.composedPath().indexOf(host) >= 0; }
  // Registered before the page's own listeners, so the page never sees keys typed into the find bar
  ['keydown', 'keypress', 'keyup', 'input', 'beforeinput', 'paste', 'copy', 'cut'].forEach(function (type) {
    window.addEventListener(type, function (e) {
      if (!fromBar(e)) return;
      if (type === 'keydown') {
        if (e.key === 'Escape') { e.preventDefault(); close(); }
        else if (e.key === 'Enter') { e.preventDefault(); if (e.shiftKey) prev(); else next(); }
      } else if (type === 'input') {
        clearTimeout(timer); timer = setTimeout(search, 120);
      }
      e.stopImmediatePropagation();
    }, true);
  });
  function visible(el) {
    if (!el) return false;
    if (el.checkVisibility) return el.checkVisibility();
    return !!(el.offsetWidth || el.offsetHeight || el.getClientRects().length);
  }
  // The block (paragraph, cell, list item...) a text node sits in, so words split over <span>s still match but text
  // in two different paragraphs doesn't run together
  function blockOf(el, cache) {
    var chain = [], b = null;
    for (var e = el; e; e = e.parentElement) {
      if (cache.has(e)) { b = cache.get(e); break; }
      chain.push(e);
      var d = getComputedStyle(e).display;
      if (d.indexOf('inline') !== 0 && d !== 'contents') { b = e; break; }
    }
    chain.forEach(function (c) { cache.set(c, b); });
    return b;
  }
  // Every match, also across neighbouring text nodes (<span>work</span><span>space</span> finds "workspace")
  function collect(q) {
    var found = [], needle = q.toLowerCase();
    var walker = document.createTreeWalker(document.body || document.documentElement, NodeFilter.SHOW_TEXT, {
      acceptNode: function (n) {
        var p = n.parentElement;
        if (!p || !n.data || p.closest('script,style,noscript,[data-hub-overlay]')) return NodeFilter.FILTER_REJECT;
        return NodeFilter.FILTER_ACCEPT;
      }
    });
    var nodes = [], starts = [], text = '', blocks = new Map(), lastBlock, n;
    while ((n = walker.nextNode())) {
      var b = blockOf(n.parentElement, blocks);
      if (nodes.length && b !== lastBlock) text += '\u0000';   // never matched: a search can't cross paragraphs
      lastBlock = b;
      nodes.push(n); starts.push(text.length);
      text += n.data.toLowerCase();
    }
    // the node holding character `at` (the last node starting at or before it)
    function nodeAt(at) {
      var lo = 0, hi = nodes.length - 1;
      while (lo < hi) { var mid = (lo + hi + 1) >> 1; if (starts[mid] <= at) lo = mid; else hi = mid - 1; }
      return lo;
    }
    var seen = new Map(), i = text.indexOf(needle);
    while (i >= 0 && found.length < 1000) {
      var a = nodeAt(i), z = nodeAt(i + needle.length - 1);
      var p = nodes[a].parentElement;
      if (!seen.has(p)) seen.set(p, visible(p));
      if (seen.get(p)) {
        var r = document.createRange();
        r.setStart(nodes[a], i - starts[a]);
        r.setEnd(nodes[z], Math.min(i + needle.length - starts[z], nodes[z].data.length));
        found.push(r);
      }
      i = text.indexOf(needle, i + needle.length);
    }
    return found;
  }
  function paint() {
    if (hasHighlights) {
      highlights();
      hlAll.clear(); hlCurrent.clear();
      matches.forEach(function (r, i) { if (i !== current) hlAll.add(r); });
      if (matches[current]) hlCurrent.add(matches[current]);
    }
    var q = input.value;
    count.classList.toggle('none', !!q && matches.length === 0);
    count.textContent = !q ? '' : matches.length === 0 ? 'No matches' : (current + 1) + ' of ' + matches.length + (matches.length >= 1000 ? '+' : '');
    var r = matches[current];
    if (r) {
      var el = r.startContainer.parentElement;
      var box = r.getBoundingClientRect();
      if (el && (box.top < 60 || box.bottom > innerHeight - 20)) el.scrollIntoView({ block: 'center' });
      if (!hasHighlights) { var sel = getSelection(); sel.removeAllRanges(); sel.addRange(r); }
    }
  }
  function search() {
    var q = input.value;
    matches = q ? collect(q) : [];
    current = matches.length ? 0 : -1;
    // start from the first match below the top of the window, as a browser does
    for (var i = 0; i < matches.length; i++) { if (matches[i].getBoundingClientRect().top >= 0) { current = i; break; } }
    paint();
  }
  function stale() { return matches.some(function (r) { return !r.startContainer.isConnected; }); }
  function move(d) {
    if (!host || !input.value) return open();
    if (!matches.length || stale()) { search(); if (d < 0 && matches.length) { current = (current - 1 + matches.length) % matches.length; paint(); } return; }
    current = (current + d + matches.length) % matches.length;
    paint();
  }
  function next() { move(1); }
  function prev() { move(-1); }
  function open() {
    addPageStyle();
    if (!host || !host.isConnected) build();
    host.style.display = '';
    input.focus(); input.select();
    if (input.value) search();
  }
  function close() {
    if (!host) return;
    host.style.display = 'none';
    matches = []; current = -1;
    if (hlAll) { hlAll.clear(); hlCurrent.clear(); }
  }
  window.__hubFind = { open: open, next: next, prev: prev, close: close };
})();"#
}

/// Evaluates `expr` in the page and reports the result back to Hub (`kind` says what the answer is for).
pub fn probe_js(service_id: &str, kind: &str, expr: &str) -> String {
    // The expression goes inside parentheses, so a trailing ";" (as in the Slack token script) would be a syntax error
    let expr = expr.trim().trim_end_matches(';').trim_end();
    format!(
        "(function(){{ var v = null; try {{ v = ({expr}); }} catch (e) {{}} try {{ window.__TAURI_INTERNALS__.invoke('page_probe', {{ service: '{service_id}', kind: '{kind}', value: v === undefined ? null : v }}); }} catch (e) {{}} }})();"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_parsers() {
        assert_eq!(slack_title("(3) Slack | team"), 3);
        assert_eq!(slack_title("[2] foo"), 2);
        assert_eq!(slack_title("* general | team"), 1);
        assert_eq!(slack_title("! dm"), 1);
        assert_eq!(slack_title("Slack"), 0);
        assert_eq!(gmail_title("Inbox (12) - me@x.com - Gmail"), 12);
        assert_eq!(whatsapp_title("(4) WhatsApp"), 4);
        assert_eq!(whatsapp_title("WhatsApp (4)"), 0);
    }

    #[test]
    fn links_in_the_signed_in_app_leave_for_the_browser_but_sign_in_flows_stay() {
        let slack = service("slack").unwrap();
        let in_app = Some(("app.slack.com", "/client/T1/C1"));
        assert!(!slack.stays_in_app("github.com", in_app), "a GitHub link posted in a message opens in the browser");
        assert!(!slack.stays_in_app("docs.google.com", in_app));
        assert!(!slack.stays_in_app("example.com", in_app));
        assert!(!slack.stays_in_app("notslack.com", in_app));
        assert!(slack.stays_in_app("acme.slack.com", in_app), "message permalinks stay");
        // sign in
        assert!(slack.stays_in_app("github.com", Some(("acme.slack.com", "/sign_in_with_password"))));
        assert!(slack.stays_in_app("accounts.google.com", Some(("slack.com", "/signin"))));
        assert!(slack.stays_in_app("github.com", Some(("github.com", "/login"))));
        assert!(slack.stays_in_app("accounts.google.com", None));
        let gmail = service("gmail").unwrap();
        assert!(!gmail.stays_in_app("docs.google.com", Some(("mail.google.com", "/mail/u/0/"))));
        assert!(gmail.stays_in_app("accounts.google.com", Some(("accounts.google.com", "/"))));
        let wa = service("whatsapp").unwrap();
        assert!(!wa.stays_in_app("github.com", Some(("web.whatsapp.com", "/"))));
    }

    #[test]
    fn video_calls_always_open_in_the_browser() {
        let cal = service("calendar").unwrap();
        let in_app = Some(("calendar.google.com", "/calendar/u/0/r"));
        assert!(!cal.stays_in_app("meet.google.com", in_app));
        assert!(!cal.stays_in_app("meet.google.com", None), "even where google.com would stay (a sign-in screen)");
        assert!(!cal.stays_in_app("us02web.zoom.us", in_app));
        assert!(!service("slack").unwrap().stays_in_app("teams.microsoft.com", Some(("slack.com", "/signin"))));
        assert!(cal.stays_in_app("calendar.google.com", in_app));
        assert!(cal.stays_in_app("accounts.google.com", Some(("accounts.google.com", "/signin"))), "signing in stays");
        assert!(is_call("Meet.Google.com") && !is_call("notzoom.us") && !is_call("google.com"));
    }

    #[test]
    fn calendar_reads_meetings_from_todays_page_out_of_sight() {
        let cal = service("calendar").unwrap();
        // the day view always shows today, even when weekends are hidden in the week view
        assert!(cal.background_url.is_some_and(|u| u.ends_with("/r/day")));
        assert!(cal.background_start_js.is_some() && cal.sleep_cycle.is_some());
        for other in ["slack", "gmail", "whatsapp"] {
            let s = service(other).unwrap();
            assert!(s.background_url.is_none() && s.background_start_js.is_none(), "{other}");
        }
    }

    #[test]
    fn calendar_shares_gmails_google_login() {
        let (gmail, cal) = (service("gmail").unwrap(), service("calendar").unwrap());
        assert_eq!(gmail.store, cal.store);
        assert_eq!(gmail.profile, cal.profile);
        for other in ["slack", "whatsapp"] {
            assert_ne!(service(other).unwrap().store, gmail.store, "{other} keeps its own login");
        }
    }

    #[test]
    fn the_safari_identity_has_the_parts_google_looks_for() {
        let ua = safari_ua_for("27.2");
        assert!(ua.contains("AppleWebKit/605.1.15") && ua.contains("Version/27.2 Safari/605.1.15"), "{ua}");
        assert!(ua.starts_with("Mozilla/5.0 (Macintosh;"));
    }

    #[test]
    fn only_a_real_looking_version_is_used() {
        assert_eq!(clean_safari_version("27.2\n").as_deref(), Some("27.2"));
        assert_eq!(clean_safari_version("18").as_deref(), Some("18"));
        for bad in ["", "  ", "Safari 27", "27.2; rm -rf", "x27.2", ".5", "27.2.1.4.5.6.7.8"] {
            assert_eq!(clean_safari_version(bad), None, "{bad:?}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn on_macos_every_service_presents_as_a_browser_it_knows() {
        // WebKit's own default (no UA override) has no "Safari/" part, and Gmail refuses it as an unsupported browser.
        for svc in SERVICES {
            let ua = (svc.user_agent)().unwrap_or_else(|| panic!("{} has no user agent override on macOS", svc.id));
            assert!(ua.contains("Safari/"), "{}: {ua}", svc.id);
        }
    }

    #[test]
    fn shortcut_script_reports_the_expected_kinds() {
        let js = shortcuts_js();
        for kind in ["'select'", "'reload'", "'hide'", "'step'", "'zoom'"] {
            assert!(js.contains(kind), "{kind}");
        }
        assert!(js.contains("e.ctrlKey") && js.contains("invoke('shortcut'"));
    }

    #[test]
    fn the_find_bar_offers_what_the_menu_calls_and_keeps_its_keys_from_the_page() {
        let js = find_bar_js();
        assert!(js.contains("window.__hubFind = { open: open, next: next, prev: prev, close: close }"));
        assert!(js.contains("stopImmediatePropagation") && js.contains("data-hub-overlay"));
        // the dark-mode filter flips Huburt's overlays back, like images, so the bar isn't inverted in Gmail
        assert!(dark_filter_js(None).contains("html [data-hub-overlay]"));
    }

    #[test]
    fn the_mouse_side_buttons_go_back_and_forward() {
        let js = mouse_history_js();
        assert!(js.contains("e.button === 3") && js.contains("history.back()"));
        assert!(js.contains("e.button === 4") && js.contains("history.forward()"));
    }

    #[test]
    fn a_test_copy_never_shares_a_login_with_the_real_one() {
        for svc in SERVICES {
            assert_ne!(test_store(svc.store), svc.store, "{}", svc.id);
            assert!(SERVICES.iter().all(|other| test_store(svc.store) != other.store), "{}", svc.id);
        }
    }

    #[test]
    fn probes_accept_expressions_that_end_with_a_semicolon() {
        let js = probe_js("slack", "harvest", "(function () { return 1; })();");
        assert!(js.contains("v = ((function () { return 1; })());"), "{js}");
        assert!(!js.contains(";);"));
    }

    #[test]
    fn dark_filter_flips_images_only_when_page_is_inverted() {
        let js = dark_filter_js(Some("dark"));
        assert!(js.contains("html:has(body:not(.dark)) img"));
        assert!(!js.contains("'img, picture"));
        assert!(dark_filter_js(None).contains("html img"));
        // Page and images must share one filter, or images come out looking like negatives.
        let page = "filter: invert(1) hue-rotate(180deg); }";
        assert!(js.contains(page) && !js.contains("invert(0."));
        assert_eq!(js.matches("invert(1) hue-rotate(180deg)").count(), 2);
    }
}
