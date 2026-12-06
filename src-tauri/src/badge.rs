//! The unread number on the app's own icon while its window is open: the Dock icon's badge on macOS, a small red overlay on
//! the taskbar button on Windows. It is the same number as the menu bar / tray red dot (`Core::tray_count`).
use crate::hub::Hub;
use std::sync::{
    atomic::{AtomicU32, Ordering},
    Arc,
};
use tauri::Manager;

/// The last number shown, so it can be put back when the Dock icon reappears (it is hidden with the window).
static SHOWN: AtomicU32 = AtomicU32::new(0);

/// Shows `count` on the app icon (0 clears it). Runs on the UI thread.
pub fn update(hub: &Arc<Hub>, count: u32) {
    SHOWN.store(count, Ordering::SeqCst);
    apply(hub);
}

/// Puts the badge back (after the window, and with it the Dock icon, is shown again). Runs on the UI thread.
pub fn apply(hub: &Arc<Hub>) {
    let count = SHOWN.load(Ordering::SeqCst);
    let Some(win) = hub.app.get_window("main") else { return };
    #[cfg(target_os = "macos")]
    {
        let _ = win.set_badge_label((count > 0).then(|| label(count)));
    }
    #[cfg(windows)]
    {
        let icon = (count > 0).then(|| tauri::image::Image::new_owned(overlay(count), OVERLAY as u32, OVERLAY as u32));
        let _ = win.set_overlay_icon(icon);
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = (win, count);
}

/// A new message arrived while the window is open but you're in another app: flash the taskbar button (Windows) or bounce the
/// Dock icon once (macOS). Runs on the UI thread.
pub fn ask_for_attention(hub: &Arc<Hub>) {
    if let Some(win) = hub.app.get_window("main") {
        let _ = win.request_user_attention(Some(tauri::UserAttentionType::Informational));
    }
}

#[cfg(any(target_os = "macos", test))]
fn label(count: u32) -> String { if count > 99 { "99+".into() } else { count.to_string() } }

/// What the overlay says: a digit, or "9+" (the overlay is drawn at 16x16, so two digits are the most that stay readable).
#[cfg(any(windows, test))]
fn overlay_text(count: u32) -> String { if count > 9 { "9+".into() } else { count.to_string() } }

#[cfg(any(windows, test))]
const OVERLAY: usize = 32;

/// 3x5 pixel glyphs, one row per entry, high bit on the left.
#[cfg(any(windows, test))]
fn glyph(c: char) -> [u8; 5] {
    match c {
        '0' => [0b111, 0b101, 0b101, 0b101, 0b111],
        '1' => [0b010, 0b110, 0b010, 0b010, 0b111],
        '2' => [0b111, 0b001, 0b111, 0b100, 0b111],
        '3' => [0b111, 0b001, 0b111, 0b001, 0b111],
        '4' => [0b101, 0b101, 0b111, 0b001, 0b001],
        '5' => [0b111, 0b100, 0b111, 0b001, 0b111],
        '6' => [0b111, 0b100, 0b111, 0b101, 0b111],
        '7' => [0b111, 0b001, 0b010, 0b010, 0b010],
        '8' => [0b111, 0b101, 0b111, 0b101, 0b111],
        '9' => [0b111, 0b101, 0b111, 0b001, 0b111],
        '+' => [0b000, 0b010, 0b111, 0b010, 0b000],
        _ => [0; 5],
    }
}

/// A red disc with the count in white, as RGBA.
#[cfg(any(windows, test))]
fn overlay(count: u32) -> Vec<u8> {
    let text = overlay_text(count);
    let chars: Vec<char> = text.chars().collect();
    let scale = if chars.len() == 1 { 4 } else { 3 };
    let (text_w, text_h) = ((chars.len() * 4 - 1) * scale, 5 * scale);
    let (left, top) = ((OVERLAY - text_w) / 2, (OVERLAY - text_h) / 2);
    let ink = |x: usize, y: usize| -> bool {
        if x < left || y < top || x >= left + text_w || y >= top + text_h { return false; }
        let (gx, gy) = ((x - left) / scale, (y - top) / scale);
        let (ci, col) = (gx / 4, gx % 4);
        col < 3 && glyph(chars[ci])[gy] & (0b100 >> col) != 0
    };
    let c = OVERLAY as f32 / 2.0;
    let mut px = vec![0u8; OVERLAY * OVERLAY * 4];
    for y in 0..OVERLAY {
        for x in 0..OVERLAY {
            // anti-aliased edge: 4x4 samples per pixel
            let mut cover = 0.0;
            for sy in 0..4 {
                for sx in 0..4 {
                    let (px_, py_) = (x as f32 + (sx as f32 + 0.5) / 4.0, y as f32 + (sy as f32 + 0.5) / 4.0);
                    if ((px_ - c).powi(2) + (py_ - c).powi(2)).sqrt() <= c - 0.5 { cover += 1.0 / 16.0; }
                }
            }
            if cover == 0.0 { continue; }
            let i = (y * OVERLAY + x) * 4;
            let rgb = if ink(x, y) { [255, 255, 255] } else { [232, 17, 35] };   // Windows' own notification red
            px[i..i + 3].copy_from_slice(&rgb);
            px[i + 3] = (cover * 255.0) as u8;
        }
    }
    px
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn big_numbers_are_shortened() {
        assert_eq!(label(7), "7");
        assert_eq!(label(150), "99+");
        assert_eq!(overlay_text(9), "9");
        assert_eq!(overlay_text(12), "9+");
    }

    #[test]
    fn the_overlay_is_a_red_disc_with_white_ink_in_the_middle() {
        let px = overlay(8);
        assert_eq!(px.len(), OVERLAY * OVERLAY * 4);
        let at = |x: usize, y: usize| { let i = (y * OVERLAY + x) * 4; [px[i], px[i + 1], px[i + 2], px[i + 3]] };
        assert_eq!(at(0, 0)[3], 0, "corners are transparent");
        assert_eq!(at(16, 16), [255, 255, 255, 255], "the middle of an 8 is ink");
        assert_eq!(at(16, 4), [232, 17, 35, 255], "above the digit is the red disc");
        let white = |n: u32| { let p = overlay(n); p.chunks(4).filter(|c| c[0] == 255 && c[1] == 255).count() };
        assert!(white(1) < white(8), "different digits draw differently");
    }
}
