//! Remembering where the window was: it reopens at the same place and size, on the same screen, unless that screen is gone.
use crate::{hub::Hub, settings::WindowPlace};
use std::{sync::Arc, time::Instant};
use tauri::{PhysicalPosition, Window};

/// A screen's usable area, in physical pixels.
#[derive(Clone, Copy, Debug)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Whether a window at `place` (outer top-left corner, `width_px` wide) would still have enough of its title bar on one of
/// `screens` to be grabbed and moved. A screen that has been unplugged, or moved in the display arrangement, fails this, and
/// the window is then centred instead of opening somewhere it can't be reached.
pub fn reachable(place: &WindowPlace, width_px: i32, screens: &[Area]) -> bool {
    const GRAB_W: i32 = 120; // enough of the title bar to drag
    const GRAB_H: i32 = 30;
    screens.iter().any(|s| {
        let overlap_w = (place.x + width_px).min(s.x + s.width) - place.x.max(s.x);
        let title_top_inside = place.y >= s.y && place.y + GRAB_H <= s.y + s.height;
        overlap_w >= GRAB_W && title_top_inside
    })
}

/// Puts a freshly built window where it was last time. Call before it is shown.
pub fn restore(win: &Window, place: Option<WindowPlace>) {
    let Some(place) = place else { return };
    let scale = win.scale_factor().unwrap_or(1.0);
    let screens: Vec<Area> = win.available_monitors().unwrap_or_default().iter().map(|m| {
        let (p, s) = (m.work_area().position, m.work_area().size);
        Area { x: p.x, y: p.y, width: s.width as i32, height: s.height as i32 }
    }).collect();
    if !reachable(&place, (place.width * scale) as i32, &screens) {
        crate::log("window: last place is off every screen, centring");
        return;
    }
    let _ = win.set_size(tauri::LogicalSize::new(place.width, place.height));
    let _ = win.set_position(PhysicalPosition::new(place.x, place.y));
    if place.maximized {
        let _ = win.maximize();
    }
}

/// The window moved or was resized: remember where it is now (written to disk a moment later, so a drag is one write).
/// While maximised, the size and place underneath are kept, so un-maximising next time goes back to them.
pub fn remember(hub: &Arc<Hub>, win: &Window) {
    if win.is_minimized().unwrap_or(false) || !win.is_visible().unwrap_or(false) {
        return; // Windows parks minimised windows at -32000, -32000
    }
    let maximized = win.is_maximized().unwrap_or(false);
    let (Ok(pos), Ok(size)) = (win.outer_position(), win.inner_size()) else { return };
    let scale = win.scale_factor().unwrap_or(1.0);
    let mut c = hub.core.lock().unwrap();
    let place = match (maximized, c.settings.window) {
        (true, Some(prev)) => WindowPlace { maximized: true, ..prev },
        (true, None) => return,
        (false, _) => WindowPlace { x: pos.x, y: pos.y, width: size.width as f64 / scale, height: size.height as f64 / scale, maximized: false },
    };
    if c.settings.window != Some(place) {
        c.settings.window = Some(place);
        c.save_soon(Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(x: i32, y: i32) -> WindowPlace { WindowPlace { x, y, width: 1100.0, height: 760.0, maximized: false } }
    const LAPTOP: Area = Area { x: 0, y: 25, width: 1512, height: 920 };
    const RIGHT: Area = Area { x: 1512, y: 0, width: 2560, height: 1415 };

    #[test]
    fn a_window_on_a_connected_screen_goes_back_there() {
        assert!(reachable(&place(200, 100), 1100, &[LAPTOP]));
        assert!(reachable(&place(2000, 300), 1100, &[LAPTOP, RIGHT]));
    }

    #[test]
    fn a_window_on_an_unplugged_screen_is_centred_instead() {
        assert!(!reachable(&place(2000, 300), 1100, &[LAPTOP]));
        assert!(!reachable(&place(-3000, 100), 1100, &[LAPTOP]));
    }

    #[test]
    fn the_title_bar_must_be_reachable() {
        assert!(!reachable(&place(200, -500), 1100, &[LAPTOP]), "title bar above the top of the screen");
        assert!(!reachable(&place(200, 930), 1100, &[LAPTOP]), "title bar below the bottom");
        assert!(!reachable(&place(1450, 100), 1100, &[LAPTOP]), "only a sliver on the right edge");
        assert!(reachable(&place(1300, 100), 1100, &[LAPTOP]), "partly off the edge is fine if it can still be dragged");
    }
}
