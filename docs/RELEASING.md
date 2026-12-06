# Releasing Huburt

## Making a release

1. Bump the version in the three places it lives: `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml` and
   `src-tauri/Cargo.lock` (run `cargo check` after editing `Cargo.toml`).
2. Merge that to `main`, then tag it: `git tag v0.2.0 && git push origin v0.2.0`.
3. `.github/workflows/release.yml` builds the Windows installers and the macOS download, attaches them to a GitHub release
   with checksums, and publishes the update (below). Nothing else to do: installed copies pick it up within about six hours.

## How updates work

Installed copies check `https://github.com/ashalliants/huburt/releases/download/update-feed/latest.json` a minute after they
start and every six hours. The release workflow writes that file on a fixed release called **update-feed** (0.x releases are
pre-releases, which GitHub's "latest release" link skips, so the feed can't live there). Leave that release alone.

Each update is signed with the updater key. Its public half is `plugins.updater.pubkey` in `tauri.conf.json`; the private
half is the `TAURI_SIGNING_PRIVATE_KEY` repository secret (a backup is kept outside the repository by whoever made it).
An update whose signature doesn't match, or that was signed for a different version than `latest.json` claims
(`requireSignedVersion`), is refused.

**Losing the private key** means installed copies can never update themselves again: people would have to download a new
version by hand once, after a new key is put in place. Keep the backup safe.

What people see: the update downloads quietly, then **Restart to update** appears at the foot of the sidebar and at the top
of the menu bar / tray menu. On macOS the new app is already in place, so it also starts the next time Huburt does. On
Windows the installer runs when they choose Restart to Update, or when they quit Huburt.

Only installed copies update (`updates::enabled`): not a build run from a source folder, not a macOS copy loading its core
from Application Support (`./build.sh` development builds) or from `HUBURT_CORE`. `HUB_NO_UPDATES=1` turns it off.

## Code signing

Until the secrets below exist, releases are built exactly as before (macOS signed ad-hoc, Windows unsigned) and the release
run shows a warning. Add them under **Settings → Secrets and variables → Actions** and the next release is signed.
Add all of a platform's secrets: with only some of them, the release run stops and names the ones still missing.

**Protect the release tags.** A release run builds and signs whatever the tag points at, using the workflow file from
that same commit, so anyone who can push a `v*` tag can use the signing secrets. Add a tag ruleset (Settings → Rules →
Rulesets → New tag ruleset, target `v*`) that only lets the maintainers create, update or delete those tags.

The secrets are only handed to the steps that use them. The build tools are installed, at pinned versions, before any
secret is present, and the updater key is used only after the build, to sign the finished update files.

### macOS: Developer ID and notarisation

Needs an Apple Developer Program membership (USD 99 a year).

1. In Xcode (Settings → Accounts → Manage Certificates) or at developer.apple.com, create a **Developer ID Application**
   certificate. Export it from Keychain Access as a `.p12` with a password.
2. Create an app-specific password for your Apple ID at appleid.apple.com (Sign-In and Security → App-Specific Passwords).
3. Add these secrets:

| Secret | Value |
|---|---|
| `APPLE_CERTIFICATE` | `base64 -i certificate.p12 \| pbcopy`, pasted |
| `APPLE_CERTIFICATE_PASSWORD` | the `.p12` password |
| `APPLE_SIGNING_IDENTITY` | `Developer ID Application: Your Name (TEAMID)` (`security find-identity -v -p codesigning`) |
| `APPLE_ID` | your Apple ID email |
| `APPLE_APP_PASSWORD` | the app-specific password |
| `APPLE_TEAM_ID` | the 10-character team ID |

The app is then signed with the hardened runtime, notarised and stapled, so it opens with no Gatekeeper warning. A bonus:
macOS ties the WhatsApp keychain approval to the signing identity instead of the exact build, so "Always Allow" survives
updates.

### Windows: Azure Artifact Signing (formerly Trusted Signing)

The cheapest route for individuals and small companies (about USD 10 a month); identity validation can take a few days.

1. In the Azure portal, create a **Trusted Signing account** and a **certificate profile** (Public Trust), and complete the
   identity validation.
2. Create an app registration (Microsoft Entra ID → App registrations), give it a client secret, and grant it the
   **Trusted Signing Certificate Profile Signer** role on the account.
3. Add these secrets:

| Secret | Value |
|---|---|
| `AZURE_TENANT_ID` | the directory (tenant) ID |
| `AZURE_CLIENT_ID` | the app registration's client ID |
| `AZURE_CLIENT_SECRET` | its client secret |
| `AZURE_SIGNING_ENDPOINT` | the account's endpoint, e.g. `https://weu.codesigning.azure.net` |
| `AZURE_SIGNING_ACCOUNT` | the Trusted Signing account name |
| `AZURE_SIGNING_PROFILE` | the certificate profile name |

The installers and the app inside them are then signed (`artifact-signing-cli`, through Tauri's `signCommand`). SmartScreen
builds trust in a new certificate over the first few hundred downloads, so a warning can still appear early on.
