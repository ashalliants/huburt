//! Updates. A minute after start, and every six hours, Huburt asks GitHub whether there is a newer version, downloads it
//! quietly, and then offers "Restart to Update" in the sidebar and the menu bar / tray menu. Nothing is asked first: the
//! download is checked against Huburt's own signing key before anything is installed.
//!
//! - macOS: the new app replaces the old one as soon as it has downloaded, so it runs from the next start whatever you do;
//!   Restart to Update just restarts now.
//! - Windows: the installer runs when you choose Restart to Update (and Huburt starts again), or when you quit.
//!
//! Only installed copies update themselves (not a build you are running from a source folder).
use crate::{hub::Hub, native};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tauri_plugin_updater::UpdaterExt;

const FIRST_CHECK: Duration = Duration::from_secs(60);
const EVERY: Duration = Duration::from_secs(6 * 3600);

/// An update that has downloaded and is waiting for a restart.
struct Ready {
    version: String,
    /// Windows: the installer, run on restart or quit.
    #[cfg(windows)]
    pending: (tauri_plugin_updater::Update, Vec<u8>),
}

static READY: Mutex<Option<Ready>> = Mutex::new(None);

/// The version waiting for a restart, if any.
pub fn ready_version() -> Option<String> { READY.lock().unwrap().as_ref().map(|r| r.version.clone()) }

/// What decides whether a copy updates itself.
#[derive(Clone, Copy)]
struct ThisCopy {
    release_build: bool,
    switched_off: bool,
    installed: bool,
    core_bundled: bool,
    test_copy: bool,
}

/// Only a release build that is installed, runs its own bundled core, isn't a test copy and hasn't had updates switched off.
/// Anything else would be replaced by the release build behind a developer's back.
fn updates_itself(c: ThisCopy) -> bool {
    c.release_build && !c.switched_off && c.installed && c.core_bundled && !c.test_copy
}

/// Whether this copy updates itself (see `updates_itself`): not a build run from a source folder, not one with a core
/// library from elsewhere (`HUBURT_CORE`, or a development build's core in Application Support), not a test copy.
/// `HUB_NO_UPDATES` turns it off.
pub fn enabled() -> bool {
    updates_itself(ThisCopy {
        release_build: !cfg!(debug_assertions),
        switched_off: std::env::var_os("HUB_NO_UPDATES").is_some(),
        installed: native::is_installed(),
        core_bundled: core_is_bundled(),
        test_copy: native::is_test_copy(),
    })
}

/// macOS: the core library is the one inside this app, so an update replaces what is actually running.
#[cfg(target_os = "macos")]
fn core_is_bundled() -> bool {
    if std::env::var("HUBURT_CORE").is_ok() { return false; }
    let bundled_core = std::env::current_exe().ok().and_then(|e| e.parent()?.parent().map(|c| c.join("Frameworks/libhuburt_core.dylib")));
    bundled_core.is_some_and(|p| p.exists())
}

#[cfg(not(target_os = "macos"))]
fn core_is_bundled() -> bool { true }

/// Starts checking in the background.
pub fn start(hub: &Arc<Hub>) {
    if !enabled() {
        crate::log("updates: off (not an installed copy)");
        return;
    }
    let hub = hub.clone();
    std::thread::spawn(move || {
        std::thread::sleep(FIRST_CHECK);
        loop {
            if ready_version().is_none() {
                check_and_download(&hub);
            }
            std::thread::sleep(EVERY);
        }
    });
}

fn check_and_download(hub: &Arc<Hub>) {
    let result = tauri::async_runtime::block_on(async {
        let updater = hub.app.updater()?;
        let Some(update) = updater.check().await? else { return Ok::<_, tauri_plugin_updater::Error>(None) };
        crate::log(&format!("updates: {} is available, downloading", update.version));
        let bytes = update.download(|_, _| {}, || {}).await?;
        Ok(Some((update, bytes)))
    });
    let (update, bytes) = match result {
        Ok(Some(found)) => found,
        Ok(None) => { crate::log("updates: up to date"); return; }
        Err(e) => { crate::log(&format!("updates: check failed: {e}")); return; }
    };
    let version = update.version.clone();
    #[cfg(target_os = "macos")]
    {
        // Replace the app now; the running copy keeps working, and every later start is the new version
        if let Err(e) = update.install(&bytes) {
            crate::log(&format!("updates: couldn't install {version}: {e}"));
            return;
        }
        *READY.lock().unwrap() = Some(Ready { version: version.clone() });
    }
    #[cfg(windows)]
    {
        *READY.lock().unwrap() = Some(Ready { version: version.clone(), pending: (update, bytes) });
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = (update, bytes);
    crate::log(&format!("updates: {version} is ready"));
    hub.emit_state();
    hub.update_tray();
}

/// "Restart to Update".
pub fn restart_now(hub: &Arc<Hub>) {
    let Some(_version) = ready_version() else { return };
    crate::log("updates: restarting to update");
    #[cfg(target_os = "macos")]
    relaunch_when_gone(hub);
    #[cfg(windows)]
    {
        // The installer exits this copy itself, skipping the normal exit (and its save): save first. If it couldn't
        // start, the update stays ready to try again.
        hub.save_if_pending();
        if !run_installer(true) {
            crate::notify_info("Couldn't update Huburt", "The update didn't start. Try Restart to Update again in a moment.");
            hub.emit_state();
            hub.update_tray();
        }
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    hub.app.exit(0);
}

/// Quitting: on Windows, a downloaded update is installed on the way out (without starting Huburt again).
pub fn quit(hub: &Arc<Hub>) {
    #[cfg(windows)]
    {
        // Quitting still quits if the installer can't start: the update is downloaded again after the next start
        if ready_version().is_some() {
            crate::log("updates: installing on quit");
            hub.save_if_pending();   // the installer exits this copy itself, skipping the normal exit's save
            run_installer(false);
        }
    }
    hub.app.exit(0);
}

/// Runs the downloaded installer, which first exits this copy. `restart`: start Huburt again afterwards. If it can't start,
/// the update is kept (still offered as Restart to Update) and this returns false.
#[cfg(windows)]
fn run_installer(restart: bool) -> bool {
    install_waiting(&READY, |ready| {
        let (update, bytes) = &ready.pending;
        update.clone().restart_after_install(restart).install(bytes)
    })
}

/// Takes the update waiting in `slot` and installs it. On failure it goes back in the slot, so it is still offered.
/// The lock isn't held while installing.
#[cfg_attr(not(windows), allow(dead_code))]
fn install_waiting<T, E: std::fmt::Display>(slot: &Mutex<Option<T>>, install: impl FnOnce(&T) -> Result<(), E>) -> bool {
    let Some(waiting) = slot.lock().unwrap().take() else { return false };
    match install(&waiting) {
        Ok(()) => true,
        Err(e) => {
            crate::log(&format!("updates: installer failed: {e}"));
            *slot.lock().unwrap() = Some(waiting);
            false
        }
    }
}

/// macOS: quit, and open the (already replaced) app again once this process has gone. Opening it while this one still runs
/// would only hand over to it (one copy at a time) and then exit.
#[cfg(target_os = "macos")]
fn relaunch_when_gone(hub: &Arc<Hub>) {
    let bundle = std::env::current_exe().ok().and_then(|e| e.ancestors().nth(3).map(|p| p.to_path_buf()));
    if let Some(bundle) = bundle {
        let script = format!("while /bin/kill -0 {} 2>/dev/null; do /bin/sleep 0.2; done; /usr/bin/open \"$0\"", std::process::id());
        let _ = std::process::Command::new("/bin/sh").arg("-c").arg(script).arg(&bundle).spawn();
    }
    hub.app.exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    const INSTALLED: ThisCopy = ThisCopy { release_build: true, switched_off: false, installed: true, core_bundled: true, test_copy: false };

    #[test]
    fn only_an_installed_release_copy_updates_itself() {
        assert!(updates_itself(INSTALLED));
        assert!(!updates_itself(ThisCopy { release_build: false, ..INSTALLED }), "a debug build");
        assert!(!updates_itself(ThisCopy { switched_off: true, ..INSTALLED }), "HUB_NO_UPDATES");
        assert!(!updates_itself(ThisCopy { installed: false, ..INSTALLED }), "run from a build folder");
        assert!(!updates_itself(ThisCopy { core_bundled: false, ..INSTALLED }), "a development core (HUBURT_CORE, ./build.sh)");
        assert!(!updates_itself(ThisCopy { test_copy: true, ..INSTALLED }), "a test copy");
    }

    #[test]
    fn a_failed_install_keeps_the_update_waiting() {
        let slot = Mutex::new(Some("1.2.3"));
        assert!(!install_waiting(&slot, |_| Err("the installer didn't start")));
        assert_eq!(*slot.lock().unwrap(), Some("1.2.3"), "still offered as Restart to Update");
        let mut installed = None;
        assert!(install_waiting(&slot, |v| { installed = Some(*v); Ok::<_, String>(()) }));
        assert_eq!(installed, Some("1.2.3"));
        assert_eq!(*slot.lock().unwrap(), None, "installed, so no longer waiting");
        assert!(!install_waiting(&slot, |_| Ok::<_, String>(())), "nothing waiting: nothing to install");
    }

    #[test]
    fn a_development_run_never_updates() {
        // `cargo test` is a debug build run from the target folder
        assert!(!enabled());
    }

    #[test]
    fn the_feed_needs_signed_updates_for_the_version_they_claim() {
        let conf: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let updater = &conf["plugins"]["updater"];
        assert_eq!(updater["requireSignedVersion"], true);
        assert!(updater["pubkey"].as_str().is_some_and(|k| !k.is_empty()));
        assert_eq!(updater["endpoints"][0], "https://github.com/ashalliants/huburt/releases/download/update-feed/latest.json");
    }
}
