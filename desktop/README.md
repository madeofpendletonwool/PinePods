# PinePods Desktop (native)

A native PinePods client built on [GPUI](https://gpui.rs) through
[gpui-kit](https://gpui-kit.com), all Rust. It is pre-1.0, like GPUI itself, and
will replace the Tauri app in `web/src-tauri` once it covers what that app does.

## Layout

| Path | What |
| --- | --- |
| `core/` | `pinepods-core`: the API client, sign-in and saved session (keychain), cover-art cache, downloads to this computer (`core/src/downloads`), audio engine (rodio, streaming, speed, ad and silence skips), the player, system media controls (macOS Now Playing, Linux MPRIS, Windows SMTC) and the cross-device now-playing socket. It started as Firewood's engine and serves any native client. |
| `app/` | `pinepods-desktop`: the GPUI app. Views live in `src/ui`, one file per page under `src/ui/pages`. |
| `app/translations/` | Strings, one JSON file per language, in the web app's format. |
| `app/assets/` | IBM Plex Sans, Phosphor icons (SVG), the logo and placeholders. Built into the binary. |
| `scripts/seed_translations.py` | Fills desktop strings from the web app's translations where the English text matches. |
| `scripts/package.sh` | Builds the installers for this platform (see [Packages and updates](#packages-and-updates)). |
| `scripts/fetch_icons.sh` | Downloads Phosphor icons: those listed in `src/icons.rs` (regular and filled) and the web app's playlist icons. |

## Run it

```sh
cd desktop
cargo run -p pinepods-desktop
```

The first build compiles GPUI and takes a while. Linux needs the usual GPUI
packages (Vulkan, Wayland or X11, xkbcommon, fontconfig) plus ALSA for audio.

To sign in without the login screen, and without saving anything, set:

```sh
PINEPODS_SERVER=https://pods.example.com PINEPODS_API_KEY=... cargo run -p pinepods-desktop
```

Two more variables help when checking a screen:

- `PINEPODS_PAGE` opens on a page instead of Home: `search`, `feed`, `podcasts`,
  `playlists`, `queue`, `saved`, `history`, `downloads`, `settings`. `episode`,
  `podcast` and `playlist` open the first one there is; `now-playing` starts the first
  unfinished episode muted, pauses it and opens Now Playing.
- `PINEPODS_SEARCH=itunes:some words` searches on opening Search. Scopes: `library`,
  `podcastindex`, `itunes`, `youtube`.
- `PINEPODS_DEV_DOWNLOAD=3` downloads the first three Feed episodes to this computer
  at startup; `PINEPODS_DEV_PLAY_DOWNLOAD=1` plays the newest download, muted.
- `PINEPODS_DOWNLOADS_TAB=server` opens Downloads on its "On the server" tab.
- `PINEPODS_DEV_OFFLINE=1` starts as if the server were unreachable: the offline
  banner shows and the app opens on Downloads.
- `PINEPODS_THEME=Nordic` holds the app in a built-in theme (whatever the account
  uses), to check a screen in light and dark themes.
- `PINEPODS_WINDOW=900x600` opens the window at that size, to check narrow layouts.
- `PINEPODS_PAGE` also takes `collections`, `collection` (the first one you made) and
  `person` (id from `PINEPODS_DEV_PERSON`, else 1).
- `PINEPODS_DEV_EPISODE=<id>` picks the episode `episode` and `now-playing` open.
- `PINEPODS_DEV_DIALOG` opens a dialog over that page: `collections` (on `episode`),
  `rename-collection` (on `collection`), `podcast-settings` (on `podcast`).
- `PINEPODS_DEV_TAB=transcript` opens the episode page and Now Playing on the
  transcript.
- `PINEPODS_UPDATE_MANIFEST=<url>` checks that update manifest instead of the latest
  release's; it also turns the updater on in debug builds.
  `PINEPODS_DEV_UPDATE_INSTALL=1` installs what it finds without a click.

## How it fits together

- **Async.** The core runs on Tokio; GPUI has its own executors. `runtime::spawn`
  runs a future on Tokio and returns something any GPUI task can await.
- **Player state.** `ui::player::Player` mirrors the core player's state on the UI
  thread; views observe it.
- **Cover art.** `img(url)` loads through `images::ArtClient`, which answers from
  the core's art cache: the server's image proxy, shrunk covers, on disk.
  `art_colors` asks the core for a cover's accent colour (picked like the web app's,
  kept in `accents.json` beside the covers) and turns it into tints that stay
  readable in the current theme.
- **Themes.** The web app's themes (`core/src/theme`) are mapped onto gpui-kit's
  theme in `app/src/theme.rs`. The account's theme comes from the server and
  changes made here are saved back to it.
- **Downloads.** `pinepods_core::downloads::Downloads` saves episodes for offline
  listening in `<data dir>/pinepods-desktop/downloads/<server>-<user>/`, with an
  `index.json` (episode details, file, cover) so the list works without the server.
  Audio comes from where the player would stream it (the feed, or the server's
  `/stream` copy for YouTube and server downloads). Two run at once; an interrupted
  one resumes with a range request, and unfinished ones carry on at the next start.
  The player plays the file instead of streaming and still reports progress to the
  server. `app/src/downloads.rs` mirrors it for views.
- **Offline start.** When the saved session's server doesn't answer within a few
  seconds, the app opens anyway on Downloads with a banner to try again.
- **Navigation.** `ui::shell::go(Route::…, window, cx)` opens a page from anywhere;
  the back button and ⌘[ walk back. Now Playing slides over the window
  (⌘⇧P, Esc closes it).
- **Desktop integration.** `app/src/platform` holds the menu bar, the tray icon
  (`tray-icon`; KSNI on Linux, so no GTK), the macOS dock menu, the About window,
  the saved window place and last page (`desktop-window.json`) and the
  single-instance socket. App-wide commands are actions handled there, so they
  work with the window closed; shortcuts are bound in `shell::bind_keys`.
- **Look and motion.** `ui::skeleton` draws placeholders shaped like the content
  while a page loads, and `ui::cover::Cover` fades covers in as they arrive.
  `ui::motion` has the lift on cards and rows, the play/pause morph and the
  staggered entrance of fresh lists; everything animated goes through GPUI's
  animations, which stand still when "Reduce motion" (Settings, Theme) is on. Below
  1080px wide the sidebar folds to icons, rows drop their description line, the
  player bar trades its seek bar for a thin line along its top, and Now Playing
  stacks. Shared sizes (title and section type, spacing steps) are noted in
  `ui/mod.rs`.
- **Icons.** `icons::Ph` names Phosphor icons. gpui-kit's own Lucide icons inside
  components are redrawn as their Phosphor twins by an icon resolver.
- **Translations.** `t(cx, "nav.home")`, `tf(cx, "common.episode_count", &[("count", &n)])`.
  Blank or missing strings fall back to English. Add a string to `en.json`, run the
  seed script, and translate the rest in each language file.

## Upgrading GPUI

`gpui-kit` is pinned exactly and pins its own GPUI snapshot, so the version in
`app/Cargo.toml` is the one dial. gpui-kit releases roughly weekly.

## Packages and updates

```sh
cargo install cargo-packager --locked
scripts/package.sh            # or --version 0.9.3, --target x86_64-apple-darwin
```

builds a release and this platform's installers into `target/dist`: a `.dmg` and the
updater's `.app.tar.gz` on macOS (the `.app` is in `target/packages`), the NSIS setup
`.exe` and an `.msi` on Windows, a `.deb` and an AppImage on Linux. The package
settings (bundle id, icons, the `pinepods://` scheme, deb dependencies) are under
`[package.metadata.packager]` in `app/Cargo.toml`; `app/packaging/` has the icons,
extra Info.plist keys and the Linux desktop entry. The script's header lists the
variables that turn on signing and notarization.

The updater (`core/src/update.rs`, UI in `app/src/platform/updates.rs`) reads
`pinepods-desktop.json` from the latest GitHub release at startup, every 12 hours
and from Check for Updates…, and offers a new version in a strip above the page.
Packages are signed with the Tauri app's updater key (minisign) and checked against
the public key built into the app before anything runs. On macOS the new bundle
replaces the running one and the app restarts; on Windows the setup runs after the
app quits; an AppImage replaces itself; a `.deb` opens in the system's installer.
Debug builds don't check. Settings → About has the switch.

CI: `.github/workflows/desktop-ci.yml` (fmt, clippy, tests on all three platforms)
and `desktop-release.yml` (packages for every platform, uploaded to a release with
the manifest).

## Not yet

Video (YouTube episodes play as audio only).
