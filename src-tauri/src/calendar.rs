//! Meeting reminders. Every half hour (Calendar's sleep cycle) Huburt opens Google Calendar's day view out of sight, reads
//! the rest of today's meetings, with each one's video call link, and closes it again. A minute before each meeting
//! it shows a banner; Join (or a click on the banner) opens the call in the browser, where the camera and microphone are
//! set up. Nothing is stored on disk, and meeting titles never go in the log.
use crate::{hub::Hub, services};
use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// How long before a meeting the banner shows.
const AHEAD_SECS: i64 = 60;
/// A meeting that started less than this long ago still gets its banner (Huburt was asleep, or the list just arrived).
const LATE_SECS: i64 = 120;
/// At most this many meetings are kept (the page sends at most this many, earliest first).
const MAX_MEETINGS: usize = 40;

#[derive(Debug, Clone, PartialEq)]
pub struct Meeting {
    /// Unix seconds.
    pub start: i64,
    pub title: String,
    /// A video call link, only ever one of `services::CALL_HOSTS` over https.
    pub join: Option<String>,
}

#[derive(Default)]
struct State {
    meetings: Vec<Meeting>,
    /// Meetings already announced, so a refreshed list doesn't announce them again.
    reminded: HashSet<Key>,
}

/// What tells two meetings apart: start, title and call link (two meetings at the same time with the same title but
/// different calls are both announced).
type Key = (i64, String, Option<String>);

fn key(m: &Meeting) -> Key { (m.start, m.title.clone(), m.join.clone()) }

/// Lock order: the core lock (if needed) before this one, never the other way round.
static STATE: Mutex<Option<State>> = Mutex::new(None);

fn now_secs() -> i64 { SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0) }

/// Turns what the Calendar page reported into meetings. The page is not trusted: anything malformed is dropped, titles are
/// cut short, and a join link is kept only if it is an https video call link.
pub fn parse(value: &serde_json::Value) -> Vec<Meeting> {
    let Some(items) = value.as_array() else { return vec![] };
    // only the first entries are even looked at, so a huge list costs nothing (the page sends them earliest first)
    let mut out: Vec<Meeting> = items
        .iter()
        .take(MAX_MEETINGS)
        .filter_map(|v| {
            let start_ms = v.get("start")?.as_f64()?;
            if !start_ms.is_finite() || start_ms <= 0.0 { return None; }
            let title: String = v.get("title").and_then(|t| t.as_str()).unwrap_or("").trim().chars().take(120).collect();
            let join = v.get("join").and_then(|j| j.as_str()).and_then(call_link);
            Some(Meeting { start: (start_ms / 1000.0) as i64, title, join })
        })
        .collect();
    out.sort_by_key(|m| m.start);
    out.dedup();
    out.truncate(MAX_MEETINGS);
    out
}

/// `link` if it is an https link to a video call service.
fn call_link(link: &str) -> Option<String> {
    let url = tauri::Url::parse(link).ok()?;
    (url.scheme() == "https" && url.host_str().is_some_and(services::is_call)).then(|| url.to_string())
}

/// The page read a fresh list.
pub fn set(meetings: Vec<Meeting>) {
    let calls = meetings.iter().filter(|m| m.join.is_some()).count();
    crate::log(&format!("calendar: {} meetings coming up, {calls} with a call link", meetings.len()));
    let mut g = STATE.lock().unwrap();
    let st = g.get_or_insert_with(State::default);
    // forget reminders for meetings long gone, so the set doesn't grow
    let cutoff = now_secs() - 24 * 3600;
    st.reminded.retain(|(start, _, _)| *start > cutoff);
    st.meetings = meetings;
}

/// Calendar was signed out or turned off: forget its meetings, so no reminder comes from an old list, and which were
/// announced, so signing in again (perhaps as someone else) starts clean.
pub fn clear() {
    *STATE.lock().unwrap() = None;
}

/// Test aid (`HUB_TEST_STEPS=meeting:<seconds>:<wait>`): a pretend meeting with a Meet link, starting that many seconds
/// from now.
pub fn add_test_meeting(in_secs: i64) {
    set(vec![Meeting { start: now_secs() + in_secs, title: "Test meeting".into(), join: Some("https://meet.google.com/aaa-bbbb-ccc".into()) }]);
}

/// Meetings due a banner at `now`: starting within a minute, or started at most two minutes ago, and not announced yet.
fn due(meetings: &[Meeting], reminded: &HashSet<Key>, now: i64) -> Vec<Meeting> {
    meetings
        .iter()
        .filter(|m| now >= m.start - AHEAD_SECS && now < m.start + LATE_SECS)
        .filter(|m| !reminded.contains(&key(m)))
        .cloned()
        .collect()
}

/// Checks every 15 seconds for a meeting about to start.
pub fn start(hub: &Arc<Hub>) {
    let hub = hub.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(15));
        let now = now_secs();
        let to_show = {
            let mut g = STATE.lock().unwrap();
            let Some(st) = g.as_mut() else { continue };
            let list = due(&st.meetings, &st.reminded, now);
            for m in &list { st.reminded.insert(key(m)); }
            list
        };
        if to_show.is_empty() { continue; }
        let quiet = {
            let c = hub.core.lock().unwrap();
            let on = c.svcs.get("calendar").is_some_and(|s| s.enabled && !s.signed_out);
            !on || c.is_paused() || c.is_muted("calendar")
        };
        if quiet { continue; }
        for m in to_show { announce(&m, now); }
    });
}

fn announce(m: &Meeting, now: i64) {
    let title = if m.title.is_empty() { "Meeting".to_string() } else { m.title.clone() };
    let when = if now < m.start { "Starts in a minute." } else { "Starting now." };
    crate::log("calendar: meeting reminder");
    let mut info = std::collections::HashMap::new();
    let (body, category) = match &m.join {
        Some(link) => {
            info.insert("join".to_string(), link.clone());
            (format!("{when} Click to join in your browser."), Some("calendar.meeting".to_string()))
        }
        None => {
            info.insert("service".to_string(), "calendar".to_string());
            (when.to_string(), None)
        }
    };
    crate::banner::post(crate::banner::Banner { title, subtitle: "Calendar".into(), body, category, user_info: info, ..Default::default() });
}

/// Run as the out-of-sight Calendar page starts: it never gets to draw, and Calendar waits for a redraw (and for the page
/// to be on screen) before it shows a meeting's details. This stands in for both, so `READ_JS` can open them.
pub const AWAKE_JS: &str = r#"(function () {
  try {
    window.requestAnimationFrame = function (cb) { return setTimeout(function () { cb(performance.now()); }, 16); };
    window.cancelAnimationFrame = function (id) { clearTimeout(id); };
    Object.defineProperty(Document.prototype, 'visibilityState', { get: function () { return 'visible'; }, configurable: true });
    Object.defineProperty(Document.prototype, 'hidden', { get: function () { return false; }, configurable: true });
  } catch (e) {}
})();"#;

/// Reads the meetings from the Calendar page (day view) and reports them as the `events` probe. For each timed meeting still
/// to come it takes the start time from where it sits on the day's grid, then opens its details to find the title and the
/// video call link, and closes them again. Runs only in the out-of-sight copy of the page (see `AWAKE_JS`).
pub const READ_JS: &str = r#"(async function () {
  var out = [];
  try {
    var sleep = function (ms) { return new Promise(function (r) { setTimeout(r, ms); }); };
    // Waits by the clock, not by counting steps, in case the page's timers run late.
    var waitFor = async function (test, ms) {
      var end = Date.now() + ms, v;
      while (!(v = test()) && Date.now() < end) { await sleep(100); }
      return v;
    };
    // the grid appears before the meetings in it: wait for them (a day with none just waits the full time)
    await waitFor(function () { return document.querySelector('[data-datekey] [data-eventid]'); }, 10000);
    await sleep(500);
    var now = Date.now(), horizon = now + 36 * 3600 * 1000;
    var items = [];
    document.querySelectorAll('[data-datekey]').forEach(function (col) {
      var k = parseInt(col.getAttribute('data-datekey'), 10);
      if (!(k > 0)) return;
      var y = 1970 + (k >> 9), m = (k >> 5) & 15, d = k & 31;
      // The day's column is 24 hours plus a 1px border tall, and each meeting sits 1px above its start line, so this
      // gives the exact minute (checked at two zoom levels: 40 and 48px an hour).
      var h = col.getBoundingClientRect().height;
      var pxPerMin = h > 200 ? (h - 1) / 1440 : 48 / 60;   // 48px an hour is Calendar's default, if it can't be measured
      col.querySelectorAll('[data-eventid]').forEach(function (chip) {
        var top = chip.style.top || '';
        if (!/px$/.test(top)) return;
        var mins = Math.round((parseFloat(top) + 1) / pxPerMin);
        var start = new Date(y, m - 1, d, 0, mins).getTime();
        if (start >= now - 5 * 60 * 1000 && start <= horizon) items.push({ chip: chip, start: start });
      });
    });
    items.sort(function (a, b) { return a.start - b.start; });
    var calls = /(^|\.)(meet\.google\.com|zoom\.us|zoom\.com|teams\.microsoft\.com|teams\.live\.com|webex\.com|whereby\.com)$/i;
    var closeDialog = function () {
      var dlg = document.querySelector('[role="dialog"]');
      if (!dlg) return;
      var esc = { key: 'Escape', code: 'Escape', keyCode: 27, bubbles: true };
      dlg.dispatchEvent(new KeyboardEvent('keydown', esc));
      document.dispatchEvent(new KeyboardEvent('keydown', esc));
    };
    // Every meeting is reported, earliest first. Details are opened while there's time (the wake lasts 45 seconds); a
    // meeting past that is still reminded about, as "Meeting", and its banner opens Calendar.
    var started = Date.now();
    for (var i = 0; i < items.length && i < 40; i++) {
      var it = items[i], title = '', join = null;
      if (Date.now() - started > 25000) { out.push({ start: it.start, title: '', join: null }); continue; }
      it.chip.click();
      // the first one can take a few seconds (Calendar loads the details view then)
      var dlg = await waitFor(function () { return document.querySelector('[role="dialog"]'); }, 6000);
      if (dlg) {
        var heading = dlg.querySelector('[role="heading"]');
        title = heading ? heading.textContent.trim() : '';
        var links = dlg.querySelectorAll('a[href]');
        for (var j = 0; j < links.length && !join; j++) {
          try { var u = new URL(links[j].href); if (u.protocol === 'https:' && calls.test(u.hostname)) join = u.href; } catch (e) {}
        }
        closeDialog();
        // wait for it to close, so the next meeting's details aren't confused with these
        await waitFor(function () { return !document.querySelector('[role="dialog"]'); }, 3000);
      }
      out.push({ start: it.start, title: title, join: join });
    }
  } catch (e) {}
  try { window.__TAURI_INTERNALS__.invoke('page_probe', { service: 'calendar', kind: 'events', value: out }); } catch (e) {}
})();"#;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_page_list_is_checked_before_it_is_used() {
        let v = json!([
            { "start": 2_000_000_000_000.0, "title": "Stand-up", "join": "https://meet.google.com/abc-defg-hij" },
            { "start": 1_000_000_000_000.0, "title": "  Earlier  ", "join": null },
            { "start": 1_500_000_000_000.0, "title": "Phishing", "join": "https://evil.example/meet.google.com" },
            { "start": 1_600_000_000_000.0, "title": "Plain http", "join": "http://meet.google.com/abc" },
            { "start": "soon", "title": "Bad start" },
            { "title": "No start" },
            { "start": -5, "title": "Negative" },
        ]);
        let m = parse(&v);
        assert_eq!(m.len(), 4, "malformed entries are dropped");
        assert_eq!(m[0].title, "Earlier", "sorted by start, titles trimmed");
        assert_eq!(m[0].start, 1_000_000_000);
        assert_eq!(m[1].join, None, "only video call links are kept");
        assert_eq!(m[2].join, None, "only https");
        assert_eq!(m[3].join.as_deref(), Some("https://meet.google.com/abc-defg-hij"));
        assert_eq!(parse(&json!({"not": "a list"})), vec![]);
        let long = parse(&json!([{ "start": 1.0e12, "title": "x".repeat(500) }]));
        assert_eq!(long[0].title.chars().count(), 120);
    }

    #[test]
    fn a_huge_list_is_cut_before_it_is_read() {
        let many: Vec<serde_json::Value> = (0..10_000).map(|i| json!({ "start": 1.0e12 + i as f64 * 60_000.0, "title": "x" })).collect();
        let m = parse(&serde_json::Value::Array(many));
        assert_eq!(m.len(), MAX_MEETINGS);
        assert_eq!(m[0].start, 1_000_000_000, "the earliest are the ones kept");
    }

    #[test]
    fn signing_out_forgets_the_meetings() {
        set(vec![Meeting { start: now_secs() + 30, title: "Old account".into(), join: None }]);
        clear();
        assert!(STATE.lock().unwrap().is_none(), "meetings and what was announced are both forgotten");
    }

    #[test]
    fn a_meeting_is_announced_once_a_minute_before() {
        let m = Meeting { start: 10_000, title: "1:1".into(), join: None };
        let list = vec![m.clone()];
        let mut reminded = HashSet::new();
        assert!(due(&list, &reminded, 10_000 - 61).is_empty(), "too early");
        assert_eq!(due(&list, &reminded, 10_000 - 60), vec![m.clone()], "a minute before");
        assert_eq!(due(&list, &reminded, 10_000 + 90), vec![m.clone()], "a little late still counts");
        assert!(due(&list, &reminded, 10_000 + 120).is_empty(), "long started: too late to remind");
        reminded.insert(key(&m));
        assert!(due(&list, &reminded, 10_000 - 30).is_empty(), "never twice, even after the list is read again");
        // another meeting at the same time, with the same title but its own call, still gets its banner
        let other = Meeting { join: Some("https://meet.google.com/xyz".into()), ..m.clone() };
        assert_eq!(due(&[m, other.clone()], &reminded, 10_000 - 30), vec![other]);
    }
}
