//! "Copy Diagnostics" in the menu bar / tray menu: a report to paste into a bug report. The version, the system, each
//! service's state and the end of the log. Like the log, it holds counts and status only, never message text or tokens.
use crate::{hub::Hub, native};
use std::sync::Arc;

pub const ISSUES_URL: &str = "https://github.com/ashalliants/huburt/issues/new";
const LOG_LINES: usize = 200;

/// The last `n` lines of `text`.
fn tail(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

fn os_version() -> String {
    #[cfg(target_os = "macos")]
    let v = std::process::Command::new("/usr/bin/sw_vers").arg("-productVersion").output().ok().map(|o| format!("macOS {}", String::from_utf8_lossy(&o.stdout).trim()));
    #[cfg(windows)]
    let v = {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("cmd").args(["/c", "ver"]).creation_flags(0x0800_0000).output().ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    #[cfg(not(any(target_os = "macos", windows)))]
    let v: Option<String> = None;
    v.unwrap_or_else(|| std::env::consts::OS.to_string())
}

/// The whole report.
pub fn report(hub: &Arc<Hub>) -> String {
    let version = hub.app.package_info().version.to_string();
    let webview = tauri::webview_version().unwrap_or_else(|_| "unknown".into());
    let services = {
        let c = hub.core.lock().unwrap();
        let mut lines = vec![];
        for id in &c.order {
            let Some(s) = c.svcs.get(id.as_str()) else { continue };
            let mut flags = vec![];
            if !s.enabled { flags.push("turned off".to_string()); }
            if s.loaded { flags.push(if s.ready { "loaded".into() } else { "loading".into() }); } else { flags.push("asleep".into()); }
            if s.signed_out { flags.push("signed out".into()); }
            if let Some(e) = &s.error { flags.push(format!("error: {e}")); }
            if s.has_poller { flags.push(if s.poller_healthy { "checks working".into() } else { "checks not working yet".into() }); }
            if c.is_muted(id) { flags.push("muted".into()); }
            flags.push(format!("{} unread, {} quiet", s.unread, s.quiet));
            if let Some(z) = c.settings.zoom.get(id.as_str()) { flags.push(format!("zoom {}", crate::page_tools::zoom_label(*z))); }
            lines.push(format!("- {}: {}", s.def.name, flags.join(", ")));
        }
        lines.push(format!("- paused: {}, Slack show as online: {}, Gmail count: {}", c.is_paused(), c.settings.slack_online_mode, c.settings.gmail_source));
        lines.push(format!("- window open: {}", c.window_visible));
        lines.join("\n")
    };
    let log = std::fs::read_to_string(native::log_path()).map(|t| tail(&t, LOG_LINES)).unwrap_or_else(|e| format!("(no log: {e})"));
    format!(
        "Huburt {version}\n{} ({})\nWeb engine {webview}\nInstalled: {}\n\nServices\n{services}\n\nLast {LOG_LINES} log lines\n```\n{log}\n```\n",
        os_version(), std::env::consts::ARCH, native::is_installed(),
    )
}

/// Copies the report and says so.
pub fn copy(hub: &Arc<Hub>) {
    let hub = hub.clone();
    std::thread::spawn(move || {
        if native::copy_text(&report(&hub)) {
            crate::notify_with("Diagnostics copied", "Paste them into a bug report (Help → Report a Problem) so whoever helps you can see what Huburt was doing.", Default::default());
        } else {
            crate::notify_with("Couldn't copy the diagnostics", "Use Help → Open Log Folder and attach Huburt.log instead.", Default::default());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tail_keeps_the_last_lines() {
        assert_eq!(tail("a\nb\nc\nd", 2), "c\nd");
        assert_eq!(tail("a\nb", 10), "a\nb");
        assert_eq!(tail("", 3), "");
    }
}
