# Developing Huburt

Huburt is a [Tauri 2](https://tauri.app) app: Rust for the logic and the native parts, and each platform's own web engine
(WebKit on macOS, WebView2 on Windows) for the pages. There is no bundled browser and no JavaScript build step.

## Build and test

You need Rust (stable, <https://rustup.rs>). For the app bundle, also the Tauri CLI:
`cargo install tauri-cli --version "^2" --locked`.

```sh
cd src-tauri
cargo test                       # unit tests (the same ones CI runs on macOS and Windows)
cargo clippy --all-targets -- -D warnings

cd ..
./build.sh                       # macOS: build, sign, install the core library (see below)
./build.sh --install             # macOS: also copy Huburt.app to /Applications/Huburt.app
cargo tauri build --bundles nsis # Windows: installer in src-tauri/target/release/bundle/nsis/
./scripts/package-macos.sh       # macOS: the downloadable zip in dist/ (core inside the app, ad-hoc signed)
```

CI (`.github/workflows/ci.yml`) lints, tests and builds on macOS and Windows for every pull request. Pushing a tag like
`v0.1.1` (it must match the version in `tauri.conf.json`) runs `.github/workflows/release.yml`, which builds the Windows
installers and the macOS zip, attaches them to a GitHub release together with SHA-256 checksums, and marks 0.x releases as
pre-releases. It also publishes the update installed copies download, and signs the apps once the signing secrets exist: see
[Releasing](RELEASING.md). The macOS zip is also built (and uploaded as an artifact) on every pull request.

## How it works

**Pages load on demand.** `hub.rs` keeps a small state machine per service and runs it from a 250 ms scheduler. Selecting a
service loads its page (a web view); leaving it starts a 5-minute timer, after which the page is destroyed and its memory
returns to the system. A service you keep looking at, or that is set to stay online, is never unloaded.

**Unread counts without a page.** While a page is unloaded, a *poller* (`slack.rs`, `gmail.rs`) makes small HTTPS requests with
your own session:

- Slack: the `client.counts` endpoint the Slack web app uses, every 30 seconds, plus a few lookups to turn a new mention into a
  banner ("Sam in #ops: ..."). Reply and Mark as Read from a banner call Slack's `chat.postMessage` and `conversations.mark` the same way.
- Gmail: the inbox Atom feed, every 60 seconds.

Pollers need cookies (and, for Slack, a workspace token) that only a loaded page has, so Huburt loads each page once at start
for a few seconds to pick them up. They are kept in memory only, and refreshed from the page before each poll while it is
open. Pollers are blocking code run on worker threads, and are tested against a mock HTTP layer.

**Signed-out and turned-off services stay quiet.** A service that is turned off is never visited by the scheduler. One that is
signed out (the "!") is never woken or reloaded in the background either: Huburt learns it is signed out once (the startup
credential look, or the end of a WhatsApp wake), saves that in the settings (`signed_out`), and stays quiet from the next start
on. Opening the service always loads it, and while the page is open the sign-in is watched for, which clears the state and lets
the background work resume.

**WhatsApp has no light check.** It follows a sleep cycle instead: wake the page for up to 45 seconds every 5 minutes, let it
sync (the page itself raises notifications through a shim that turns web notifications into native banners), then unload.

**Window layout.** Huburt's own page (`ui/`) runs in two web views that never overlap a service page: the sidebar (a strip on
the left) and a cover shown over the content area only while the selected service isn't ready ("waking up", "can't reach",
"turned off"). The selected service's page sits in the content area once it has drawn; until then it renders off-screen so it
isn't throttled. With the window hidden, Huburt's own web views are destroyed too.

**What pages may do.** Service pages are untrusted. `src-tauri/capabilities/remote.json` allows them only a handful of
commands: report a notification, report a probe result, open an external link and (on Windows) report a shortcut. Link
clicks to other sites are intercepted in the page and opened in the default browser; sign-in providers stay in the app only
on a sign-in screen (`Service::stays_in_app` in `services.rs`).

**Threads.** Windows has a documented deadlock: creating a window or web view, or reading cookies, hangs the whole app if it is
done inside a synchronous command or an event handler (which is where the main thread runs everything). So nothing in Huburt
calls those APIs on the main thread. All window and web view work is posted to one dedicated UI thread (`ui_thread.rs`),
which runs the jobs in order; posting never blocks, and nothing on the main thread ever waits for that thread. Cookie reads
and the unread pollers run on their own worker threads. A watchdog asks the main thread to answer a tiny job every tick and,
if it stops answering for 8 seconds, writes "the main thread has not answered..." to the log together with what the UI thread
was doing, so a freeze leaves evidence.

**Locking rule.** `hub.rs` mutates its state under one lock, collects `Action`s, releases the lock, then performs them (web
view calls, HTTP). Nothing that can block on the main thread runs while the lock is held, and the core never waits for a poller either: a poller
is locked for the whole of a network request, so what the core needs to know about one (does it still need credentials?) is
reported back by the poller after each operation. Each poller lives on its own thread (`poller_actor.rs`) and is driven by
messages that are handled strictly in the order they were sent: sending never blocks, "reset, then poll" and "hand over
credentials, then poll" can't be reordered, and the state each operation reports arrives in that same order, so a stale
report can never overwrite a newer one.

### Source layout

| File | What it does |
|---|---|
| `src-tauri/src/lib.rs` | The app: setup, commands the UI and pages call. On macOS it is built as a library (see below). |
| `src-tauri/src/main.rs` | The launcher. macOS: loads the core library. Elsewhere: just runs the app. |
| `hub.rs` | Per-service state, the scheduler, muting/pausing, Slack presence, the daily greeting. |
| `slack.rs`, `gmail.rs`, `http.rs`, `pollers.rs` | The unread pollers and their HTTP layer. |
| `poller_actor.rs` | Runs each poller on its own thread, driven by ordered, non-blocking messages. |
| `webviews.rs` | The window, the sidebar and cover web views, the per-service web views, links, downloads, cookies. All of it runs on the UI thread. |
| `ui_thread.rs` | The dedicated thread that every window and web view operation is posted to (see Threads above). |
| `services.rs` | The service list, link rules, and the JavaScript injected into pages. |
| `menus.rs`, `tray.rs` | Menu bar / tray icon and menus (macOS app menu too). |
| `page_tools.rs` | Zoom, find, back / forward, next / previous service, open in browser, copy link. |
| `badge.rs`, `window_place.rs` | The unread count on the Dock / taskbar icon; remembering where the window was. |
| `updates.rs` | Checking for, downloading and installing updates (see [Releasing](RELEASING.md)). |
| `downloads.rs`, `diagnostics.rs` | Where downloads go and the banner when one finishes; the Copy Diagnostics report. |
| `banner.rs`, `banner_win.rs` | Native notification banners with Reply / Mark as Read (UserNotifications on macOS, toasts on Windows). |
| `native.rs` | Everything that differs per platform: file locations, opening links, start at login, Dock icon. |
| `settings.rs`, `types.rs` | Settings file; types shared between the scheduler and the pollers. |
| `ui/` | The sidebar and covers (plain HTML, CSS and JS). |
| `tools/measure.py`, `tools/memtest.sh` | Memory measurement. |

### Why the macOS build has two parts

macOS remembers "Always Allow" for WhatsApp's encryption key (stored by WebKit in the keychain) by the app's exact code, so
signing with a stable certificate isn't enough: every ordinary rebuild changed the app's hash and meant a new prompt. So:

- `main.rs` is a tiny launcher. It is the signed `Huburt.app` executable and never changes. It loads the real app and calls
  `huburt_main()`.
- `lib.rs` is the real app, built as `libhuburt_core.dylib`. The launcher looks for it in this order: `$HUBURT_CORE`; inside
  the app bundle (`Contents/Frameworks`, how the downloadable zip ships it); then `~/Library/Application Support/Huburt/`
  (how a local `./build.sh` updates it without touching the signed app).

`build.sh` only replaces the library in Application Support, and leaves an installed `Huburt.app` alone while the launcher's hash
is unchanged. `scripts/package-macos.sh` instead builds a self-contained, ad-hoc-signed copy for download (it never touches
the development bundle). Signing for real, and notarising, need an Apple Developer account: `SIGN_IDENTITY` and the `NOTARY_*`
variables (see the script, and [Releasing](RELEASING.md) for CI).
Changing `main.rs`, `Info.plist` or the icon changes the hash and costs one "Always Allow", so don't edit the launcher
casually. Sign with a stable local certificate ("Hub Local Signing" in `build.sh`; ad-hoc signing makes every build look
new). Windows has no keychain approval to protect, so there it is one ordinary program.

## Logs, settings and test switches

- Log: `~/Library/Logs/Huburt.log` (Windows: `%LOCALAPPDATA%\Huburt\Huburt.log`). Counts and status only.
- Settings: `~/Library/Application Support/Huburt/settings.json` (Windows: `%APPDATA%\Huburt\settings.json`);
  `HUB_SETTINGS_DIR` overrides the folder.
- `--hidden`: start in the menu bar / tray only.
- `HUB_IDLE_SECONDS`, `HUB_WAKE_INTERVAL`, `HUB_WAKE_AWAKE`, `HUB_WAKE_SETTLE`: shorten the timers.
- `HUB_TEST_STEPS="select:slack:20,probe:slack:5,hide:30,show:5"` walks through states (seconds each; also `online:work`,
  `disable:gmail`, `enable:gmail`, `meeting:65` for a pretend meeting 65 seconds away, to see its reminder, and `js:calendar` to log the value of the
  expression in `HUB_TEST_JS` on that page). `HUB_TEST_GREETING=1` sends the daily greeting after 8 seconds.
- `HUB_DEBUG_COOKIES=1` logs how many cookies each page's store holds (never their values).
- `HUB_LOG_FILE=<path>` writes the log somewhere else (to test a second copy without mixing its log with your own).
- `HUB_NO_UPDATES=1` stops an installed copy checking for updates.
- `HUB_TEST_STORES=1` gives the pages separate, empty logins, so a test copy never touches the sessions of the Huburt you use.
- Any of `HUB_SETTINGS_DIR`, `HUB_LOG_FILE` or `HUB_TEST_STORES` makes a test copy, which runs beside your Huburt instead of
  handing over to it (normally a second launch just brings the running one to the front).
- `ua:<service>` as a `HUB_TEST_STEPS` step logs the user agent that service's page reports (`ua:gmail:3`).
- macOS: run the bundle with `open -n --env NAME=value --stdout f --stderr f Huburt.app`. `HUBURT_CORE=<path>` loads a
  different core library.

## Measuring memory (macOS)

`python3 tools/measure.py snapshot > before.json` before launching, then `python3 tools/measure.py total <pid> before.json`
prints macOS physical footprint for the app plus the WebKit helper processes that appeared since (they're launched through
XPC, so they can't be found through the process tree). `tools/memtest.sh` walks the app through each service and then hides the
window, measuring after each step.

## Platform notes

### Windows

Same features as macOS, with these differences:

- **Notification area, not menu bar.** The tray icon is white or black to suit the theme; left-click shows or hides the
  window, right-click opens the menu. Closing the window hides it to the tray. Hover text is cut to Windows' 127 characters.
- **Toast notifications** with a Reply box and Mark as Read for Slack messages, built from toast XML
  (`toast_xml` in `banner.rs`, unit-tested on every platform). Huburt registers its name for toasts with a per-user registry
  key. A toast left in the Action Center from an earlier run can't be routed back after Huburt restarts, so it does nothing
  when clicked.
- **Shortcuts:** Ctrl+1..9 switch service, Ctrl+Tab / Ctrl+Shift+Tab next / previous service, Ctrl+R reloads, Ctrl+W / Ctrl+H
  hide to the tray, Ctrl+plus / minus / 0 and Ctrl+mouse wheel zoom. There is no menu bar in the window; the pages report the
  shortcuts themselves (`shortcut` command). Find (Ctrl+F, F3), back and forward (Alt+arrows, mouse side buttons) are
  WebView2's own. On macOS, Huburt draws its own find bar in the page (`find_bar_js`) and handles the mouse's side buttons.
- **Taskbar:** while the window is open, the unread count is a red overlay on the taskbar button (`badge.rs`), and the button
  flashes when a banner arrives while you're in another app.
- **Start at login** is the `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` registry entry, switched from the tray menu
  and turned on at the first launch of an installed copy.
- Pages use WebView2's own browser identity (no user-agent override). On macOS, Gmail and WhatsApp are told they are talking to the Mac's real Safari (version read from `/Applications/Safari.app`) and Slack that it is Chrome: WebKit's default has no Safari part, which Gmail rejects. Each service has its own profile folder under
  `%APPDATA%\local.huburt.app\stores\`.

### macOS

- The menu bar icon is drawn in code (white on dark, black on light menu bars) and doesn't follow the wallpaper tint.
- The yellow minimise button minimises normally; Cmd+H, Cmd+W and the red cross hide to the menu bar. Cmd+Q does nothing: only
  **Quit Huburt** quits.
- Notification permission and the WebKit keychain prompt are asked once, on first use.

## Not yet tested

- **Windows, hands-on.** Built and unit-tested by CI, not yet used on a real Windows machine. Most worth checking: how the
  sidebar, cover and service pages sit in the window, reading the pages' cookies (Gmail and Slack unread counts), the toast
  buttons, and memory use.
- **Banner buttons** (Reply, Mark as Read) haven't been clicked on either platform.
- Calls, huddles and screen sharing; Intel Macs; Windows 10.
