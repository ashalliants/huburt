//! Small settings file (order, last tab, muted/paused, turned-off services, Slack online mode, ...).
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, path::PathBuf};

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Settings {
    pub order: Vec<String>,
    pub last_selected: Option<String>,
    pub disabled: Vec<String>,
    /// service id -> unix seconds until which its banners are muted
    pub muted_until: HashMap<String, f64>,
    pub paused_until: f64,
    /// "off" | "work" | "always"
    pub slack_online_mode: String,
    /// "important" | "all"
    pub gmail_source: String,
    pub last_greeting_day: String,
    pub login_item_configured: bool,
    /// Services that were signed out when last seen. Remembered so a signed-out service stays completely quiet (no background
    /// page loads) from the moment Huburt starts, until you open it and sign in.
    pub signed_out: Vec<String>,
    /// Where the window was and how big, so it opens there next time (None: centred at the default size).
    pub window: Option<WindowPlace>,
    /// service id -> page zoom (1.0 = 100%)
    pub zoom: HashMap<String, f64>,
    /// Where downloads are saved (None: the Downloads folder).
    pub downloads_dir: Option<String>,
    /// The "Huburt is still running" note has been shown (it's shown once, the first time the window is closed).
    pub close_hint_shown: bool,
}

/// The window's place on screen: its outer top-left corner in physical pixels (monitors are laid out in those) and its
/// inner size in logical pixels (so it is the same size on a screen with a different scale).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct WindowPlace {
    pub x: i32,
    pub y: i32,
    pub width: f64,
    pub height: f64,
    pub maximized: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            order: vec![],
            last_selected: None,
            disabled: vec![],
            muted_until: HashMap::new(),
            paused_until: 0.0,
            slack_online_mode: "off".into(),
            gmail_source: "important".into(),
            last_greeting_day: String::new(),
            login_item_configured: false,
            signed_out: vec![],
            window: None,
            zoom: HashMap::new(),
            downloads_dir: None,
            close_hint_shown: false,
        }
    }
}

impl Settings {
    pub fn path() -> PathBuf {
        crate::native::settings_dir().join("settings.json")
    }

    pub fn load() -> Settings {
        std::fs::read_to_string(Self::path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    /// Writes the settings. Every save goes through here, one at a time, and `snapshot` is asked for the settings only once this
    /// call holds the write lock, so whoever writes last writes the newest: two changes made at nearly the same moment can't
    /// end up with the older one on disk, and two writers never share the temporary file.
    pub fn save_latest(snapshot: impl FnOnce() -> Settings) {
        static WRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one_at_a_time = WRITE.lock().unwrap_or_else(|e| e.into_inner());
        let settings = snapshot();
        let path = Self::path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(s) = serde_json::to_string_pretty(&settings) {
            let tmp = path.with_extension("json.tmp");
            if std::fs::write(&tmp, s).is_ok() {
                let _ = std::fs::rename(tmp, path);
            }
        }
    }

    /// Saved order first (ignoring unknown ids), then any services it doesn't mention.
    pub fn resolved_order(&self, all: &[&str]) -> Vec<String> {
        let mut out: Vec<String> = self.order.iter().filter(|id| all.contains(&id.as_str())).cloned().collect();
        out.dedup();
        for id in all {
            if !out.iter().any(|o| o == id) {
                out.push((*id).to_string());
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn order_keeps_saved_then_adds_missing() {
        let s = Settings { order: vec!["gmail".into(), "bogus".into(), "slack".into()], ..Default::default() };
        assert_eq!(s.resolved_order(&["slack", "whatsapp", "gmail"]), vec!["gmail", "slack", "whatsapp"]);
    }

    #[test]
    fn simultaneous_saves_never_lose_a_change() {
        // Eight threads each record a different signed-out service and save at the same moment. Whatever order they run in, the
        // file must end up with all eight: the last writer always writes the newest settings.
        let dir = std::env::temp_dir().join(format!("huburt-settings-race-{}", std::process::id()));
        std::env::set_var("HUB_SETTINGS_DIR", &dir);
        let shared = std::sync::Arc::new(std::sync::Mutex::new(Settings::default()));
        let threads: Vec<_> = (0..8)
            .map(|i| {
                let shared = shared.clone();
                std::thread::spawn(move || {
                    shared.lock().unwrap().signed_out.push(format!("service-{i}"));
                    Settings::save_latest(|| shared.lock().unwrap().clone());
                })
            })
            .collect();
        for t in threads { t.join().unwrap(); }
        let on_disk = Settings::load();
        assert_eq!(on_disk.signed_out.len(), 8, "{:?}", on_disk.signed_out);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn old_files_missing_fields_still_load() {
        let s: Settings = serde_json::from_str(r#"{"order":["a"]}"#).unwrap();
        assert_eq!(s.slack_online_mode, "off");
        assert_eq!(s.gmail_source, "important");
    }
}
