//! Things you do to the page you're looking at: zoom, find, back and forward, open it in the browser, copy its link; and
//! stepping to the next or previous service. Reached from the keyboard (the macOS app menu, or the pages' own shortcut
//! handler on Windows) and from a service's right-click menu.
use crate::{hub::Hub, native, services, webviews};
use std::sync::Arc;

/// The zoom levels Zoom In and Zoom Out step through, like a browser's.
pub const ZOOM_STEPS: &[f64] = &[0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0];

/// The next zoom level from `current` in direction `dir` (+1 in, -1 out, 0 back to 100%).
pub fn step_zoom(current: f64, dir: i32) -> f64 {
    match dir {
        0 => 1.0,
        d if d > 0 => ZOOM_STEPS.iter().copied().find(|z| *z > current + 0.001).unwrap_or(*ZOOM_STEPS.last().unwrap()),
        _ => ZOOM_STEPS.iter().rev().copied().find(|z| *z < current - 0.001).unwrap_or(ZOOM_STEPS[0]),
    }
}

/// "110%"
pub fn zoom_label(z: f64) -> String { format!("{}%", (z * 100.0).round() as i64) }

fn selected(hub: &Arc<Hub>) -> String { hub.core.lock().unwrap().selected.clone() }

/// A service's saved zoom (1.0 if never changed).
pub fn zoom_of(hub: &Arc<Hub>, id: &str) -> f64 { hub.core.lock().unwrap().settings.zoom.get(id).copied().unwrap_or(1.0) }

/// Zoom the selected service's page in (+1), out (-1) or back to 100% (0). Remembered per service.
pub fn zoom(hub: &Arc<Hub>, dir: i32) { zoom_service(hub, &selected(hub), dir); }

pub fn zoom_service(hub: &Arc<Hub>, id: &str, dir: i32) {
    let Some(def) = services::service(id) else { return };
    let z = hub.with(|c, a| {
        let z = step_zoom(c.settings.zoom.get(def.id).copied().unwrap_or(1.0), dir);
        if (z - 1.0).abs() < 0.001 { c.settings.zoom.remove(def.id); } else { c.settings.zoom.insert(def.id.to_string(), z); }
        a.push(crate::hub::Action::Save);
        z
    });
    crate::log(&format!("{id} zoom {}", zoom_label(z)));
    webviews::set_zoom(hub, def.id, z);
}

/// Find in the selected page: "open" the find bar, or go to the "next" / "prev" match. macOS only: on Windows, WebView2's
/// own find bar (Ctrl+F, F3) is already there and better than anything a page can draw.
pub fn find(hub: &Arc<Hub>, kind: &str) {
    let call = match kind { "next" => "next", "prev" => "prev", _ => "open" };
    webviews::focus_and_eval(hub, &selected(hub), &format!("window.__hubFind && window.__hubFind.{call}();"));
}

/// Back or forward in the selected page's own history.
pub fn history(hub: &Arc<Hub>, back: bool) {
    webviews::eval(hub, &selected(hub), if back { "history.back();" } else { "history.forward();" });
}

/// The service `dir` places along from `current` in the sidebar order, skipping those that are turned off.
pub fn neighbour(order: &[String], enabled: impl Fn(&str) -> bool, current: &str, dir: i32) -> Option<String> {
    let n = order.len() as i32;
    let start = order.iter().position(|id| id == current)? as i32;
    (1..n).map(|k| &order[(start + dir.signum() * k).rem_euclid(n) as usize]).find(|id| enabled(id)).cloned()
}

/// Select the next (+1) or previous (-1) service.
pub fn step_service(hub: &Arc<Hub>, dir: i32) {
    let next = {
        let c = hub.core.lock().unwrap();
        neighbour(&c.order, |id| c.svcs.get(id).is_some_and(|s| s.enabled), &c.selected, dir)
    };
    if let Some(id) = next { hub.select(&id); }
}

/// Opens what the service is showing in the default browser (its home page if it isn't loaded).
pub fn open_in_browser(hub: &Arc<Hub>, id: &str) {
    let Some(def) = services::service(id) else { return };
    webviews::with_page_url(hub, def.id, move |url| native::open_url(url.as_deref().unwrap_or(def.url)));
}

/// Copies the link to what the service is showing.
pub fn copy_link(hub: &Arc<Hub>, id: &str) {
    let Some(def) = services::service(id) else { return };
    webviews::with_page_url(hub, def.id, move |url| {
        let url = url.unwrap_or_else(|| def.url.to_string());
        std::thread::spawn(move || { native::copy_text(&url); });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_steps_like_a_browser() {
        assert_eq!(step_zoom(1.0, 1), 1.1);
        assert_eq!(step_zoom(1.0, -1), 0.9);
        assert_eq!(step_zoom(1.3, 0), 1.0);
        assert_eq!(step_zoom(2.0, 1), 2.0, "stops at the largest");
        assert_eq!(step_zoom(0.5, -1), 0.5, "and the smallest");
        assert_eq!(step_zoom(1.2, 1), 1.25, "an odd value moves to the next real step");
        assert_eq!(step_zoom(1.2, -1), 1.1);
        assert_eq!(zoom_label(0.67), "67%");
    }

    #[test]
    fn next_and_previous_service_wrap_and_skip_turned_off_ones() {
        let order: Vec<String> = ["slack", "gmail", "whatsapp"].iter().map(|s| s.to_string()).collect();
        let all = |_: &str| true;
        assert_eq!(neighbour(&order, all, "slack", 1).as_deref(), Some("gmail"));
        assert_eq!(neighbour(&order, all, "whatsapp", 1).as_deref(), Some("slack"));
        assert_eq!(neighbour(&order, all, "slack", -1).as_deref(), Some("whatsapp"));
        let no_gmail = |id: &str| id != "gmail";
        assert_eq!(neighbour(&order, no_gmail, "slack", 1).as_deref(), Some("whatsapp"));
        let only_slack = |id: &str| id == "slack";
        assert_eq!(neighbour(&order, only_slack, "slack", 1), None, "nowhere else to go");
    }
}
