//! Files downloaded from a page: where they go (the Downloads folder, or one you choose from the menu bar / tray icon), and a
//! banner when each one is done that shows it in Finder / Explorer when clicked.
use crate::{hub::Hub, native};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

/// The folder downloads are saved to: the one chosen in the menu, while it still exists, else the Downloads folder.
pub fn folder(hub: &Arc<Hub>) -> PathBuf {
    let chosen = hub.core.lock().unwrap().settings.downloads_dir.clone().map(PathBuf::from);
    chosen.filter(|p| p.is_dir()).unwrap_or_else(native::downloads_dir)
}

/// How the folder is named in the menu: "Downloads", or the chosen folder's own name.
pub fn folder_name(hub: &Arc<Hub>) -> String {
    let f = folder(hub);
    f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| f.display().to_string())
}

/// `name` in `dir`, numbered ("report 1.pdf") if a file of that name is already there.
pub fn unique_path(dir: &Path, name: &str, exists: impl Fn(&Path) -> bool) -> PathBuf {
    // a page chooses the name: keep only the last part, so it can't point anywhere outside the folder
    let name = Path::new(name).file_name().map(|n| n.to_string_lossy().to_string()).filter(|n| !n.is_empty()).unwrap_or_else(|| "download".into());
    let p = Path::new(&name);
    let (stem, ext) = (p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(), p.extension().map(|e| e.to_string_lossy().to_string()));
    let mut dest = dir.join(&name);
    let mut n = 1;
    while exists(&dest) {
        dest = dir.join(match &ext { Some(e) => format!("{stem} {n}.{e}"), None => format!("{stem} {n}") });
        n += 1;
    }
    dest
}

/// Remembers where each download in progress is going (macOS doesn't say when it finishes).
#[derive(Default, Clone)]
pub struct InFlight(Arc<Mutex<HashMap<String, PathBuf>>>);

impl InFlight {
    /// A page asked to download `url`, suggesting `destination`: decide where it really goes.
    pub fn requested(&self, hub: &Arc<Hub>, url: &str, destination: &mut PathBuf) {
        let name = destination.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        *destination = unique_path(&folder(hub), &name, |p| p.exists());
        self.0.lock().unwrap().insert(url.to_string(), destination.clone());
    }

    /// The download of `url` ended.
    pub fn finished(&self, url: &str, path: Option<PathBuf>, success: bool) {
        let dest = self.0.lock().unwrap().remove(url);
        let path = path.or(dest);
        let name = path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "The file".into());
        crate::log(&format!("download {}", if success { "finished" } else { "failed" }));
        match (success, path) {
            (true, Some(p)) => {
                let place = if cfg!(target_os = "macos") { "Finder" } else { "its folder" };
                crate::notify_with(&format!("Downloaded {name}"), &format!("Click to show it in {place}."), [("reveal".to_string(), p.display().to_string())].into());
            }
            (true, None) => {}
            (false, _) => crate::notify_with("Download didn't finish", &format!("{name} couldn't be saved. Try downloading it again."), Default::default()),
        }
    }
}

/// Asks for a new downloads folder (from the menu). Runs the folder picker off the main thread.
pub fn choose_folder(hub: &Arc<Hub>) {
    let hub = hub.clone();
    std::thread::spawn(move || {
        let start = folder(&hub);
        let Some(dir) = native::pick_folder("Save downloads to", &start) else { return };
        let is_default = dir == native::downloads_dir();
        hub.with(|c, a| {
            c.settings.downloads_dir = if is_default { None } else { Some(dir.display().to_string()) };
            a.push(crate::hub::Action::Save);
            a.push(crate::hub::Action::Banner);   // the menu shows the folder's name
        });
        crate::log("downloads folder changed");
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_is_already_there_is_not_overwritten() {
        let dir = Path::new("/dl");
        let taken = |p: &Path| p == Path::new("/dl/report.pdf") || p == Path::new("/dl/report 1.pdf");
        assert_eq!(unique_path(dir, "report.pdf", taken), Path::new("/dl/report 2.pdf"));
        assert_eq!(unique_path(dir, "notes", |p| p == Path::new("/dl/notes")), Path::new("/dl/notes 1"));
        assert_eq!(unique_path(dir, "new.txt", |_| false), Path::new("/dl/new.txt"));
    }

    #[test]
    fn a_page_cannot_save_outside_the_folder() {
        assert_eq!(unique_path(Path::new("/dl"), "../../etc/evil.sh", |_| false), Path::new("/dl/evil.sh"));
        assert_eq!(unique_path(Path::new("/dl"), "", |_| false), Path::new("/dl/download"));
    }
}
