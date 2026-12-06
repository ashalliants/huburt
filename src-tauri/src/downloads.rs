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

/// Where each download in progress is going, by URL, oldest first (the same URL can be downloading twice). The places
/// are also kept free: two downloads of "report.pdf" at once get "report.pdf" and "report 1.pdf", not the same file.
#[derive(Default, Clone)]
pub struct InFlight(Arc<Mutex<HashMap<String, Vec<Going>>>>);

/// One download in progress.
struct Going {
    to: PathBuf,
    /// False once a download of the same link finished without saying where: this one might be the file that finished.
    sure: bool,
}

impl InFlight {
    /// The one list every page uses: the downloads folder is shared, so the reservations must be too.
    pub fn shared() -> InFlight {
        static ALL: std::sync::OnceLock<InFlight> = std::sync::OnceLock::new();
        ALL.get_or_init(InFlight::default).clone()
    }

    /// A page asked to download `url`, suggesting `destination`: decide where it really goes.
    pub fn requested(&self, hub: &Arc<Hub>, url: &str, destination: &mut PathBuf) {
        let dir = folder(hub);
        self.reserve(&dir, url, destination, |p| p.exists());
    }

    /// Picks and reserves the place, under one lock so a download starting at the same moment can't pick it too.
    fn reserve(&self, dir: &Path, url: &str, destination: &mut PathBuf, exists: impl Fn(&Path) -> bool) {
        let name = destination.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let mut all = self.0.lock().unwrap();
        let taken = |p: &Path| exists(p) || all.values().flatten().any(|g| g.to == p);
        *destination = unique_path(dir, &name, taken);
        all.entry(url.to_string()).or_default().push(Going { to: destination.clone(), sure: true });
    }

    /// Forgets the download of `url` that ended at `path`, and returns where it went. When the system didn't say where and
    /// it can't be told which download of that link it was, one entry is forgotten (so the list doesn't grow) but no place
    /// is returned, so no banner points at a file that may still be downloading; the others of that link are then unsure.
    fn take(&self, url: &str, path: Option<&Path>) -> Option<PathBuf> {
        let mut all = self.0.lock().unwrap();
        let list = all.get_mut(url)?;
        let known = match path {
            Some(p) => list.iter().position(|g| g.to == p),
            None => (list.len() == 1 && list[0].sure).then_some(0),
        };
        let dest = match known {
            Some(i) => Some(list.remove(i).to),
            None => {
                list.remove(0);
                list.iter_mut().for_each(|g| g.sure = false);
                None
            }
        };
        if list.is_empty() { all.remove(url); }
        dest
    }

    /// The download of `url` ended.
    pub fn finished(&self, url: &str, path: Option<PathBuf>, success: bool) {
        let dest = self.take(url, path.as_deref());
        let path = path.or(dest);
        let name = path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "The file".into());
        crate::log(&format!("download {}", if success { "finished" } else { "failed" }));
        match (success, path) {
            (true, Some(p)) => {
                let place = if cfg!(target_os = "macos") { "Finder" } else { "its folder" };
                crate::notify_with(&format!("Downloaded {name}"), &format!("Click to show it in {place}."), [("reveal".to_string(), p.display().to_string())].into());
            }
            (true, None) => crate::notify_with("Download finished", "Click to open the downloads folder.", [("folder".to_string(), "1".to_string())].into()),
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
    fn two_downloads_at_once_never_share_a_file() {
        let (fl, dir) = (InFlight::default(), Path::new("/dl"));
        let (mut a, mut b, mut c) = (PathBuf::from("report.pdf"), PathBuf::from("report.pdf"), PathBuf::from("report.pdf"));
        fl.reserve(dir, "https://x/r", &mut a, |_| false);
        fl.reserve(dir, "https://x/r", &mut b, |_| false);   // the same link, clicked twice
        assert_eq!((a.as_path(), b.as_path()), (Path::new("/dl/report.pdf"), Path::new("/dl/report 1.pdf")));
        // the second finished first and said where: the first is still known
        assert_eq!(fl.take("https://x/r", Some(&b)), Some(b.clone()));
        assert_eq!(fl.take("https://x/r", None), Some(a.clone()), "only one left, so it must be that one");
        assert_eq!(fl.take("https://x/r", None), None);
        // once both are done, the name is free again (the file itself then exists, which `exists` checks)
        fl.reserve(dir, "https://x/other", &mut c, |_| false);
        assert_eq!(c, Path::new("/dl/report.pdf"));
    }

    #[test]
    fn an_unnamed_finish_never_points_at_the_wrong_file() {
        let (fl, dir) = (InFlight::default(), Path::new("/dl"));
        let (mut a, mut b) = (PathBuf::from("r.pdf"), PathBuf::from("r.pdf"));
        fl.reserve(dir, "https://x/r", &mut a, |_| false);
        fl.reserve(dir, "https://x/r", &mut b, |_| false);
        assert_eq!(fl.take("https://x/r", None), None, "two in progress: which one finished is unknown");
        assert_eq!(fl.take("https://x/r", None), None, "and the list is cleaned up all the same");
        assert!(fl.0.lock().unwrap().is_empty());
    }

    #[test]
    fn every_page_shares_one_list_of_downloads() {
        let (slack, gmail) = (InFlight::shared(), InFlight::shared());
        let (mut a, mut b) = (PathBuf::from("same.pdf"), PathBuf::from("same.pdf"));
        slack.reserve(Path::new("/shared-test"), "https://slack/f", &mut a, |_| false);
        gmail.reserve(Path::new("/shared-test"), "https://gmail/f", &mut b, |_| false);
        assert_ne!(a, b, "two services downloading the same name at once get different files");
        slack.take("https://slack/f", Some(&a));
        gmail.take("https://gmail/f", Some(&b));
    }

    #[test]
    fn a_page_cannot_save_outside_the_folder() {
        assert_eq!(unique_path(Path::new("/dl"), "../../etc/evil.sh", |_| false), Path::new("/dl/evil.sh"));
        assert_eq!(unique_path(Path::new("/dl"), "", |_| false), Path::new("/dl/download"));
    }
}
