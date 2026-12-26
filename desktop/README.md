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
  `playlists`, `queue`, `saved`, `history`, `downloads`, `stats`, `settings`. `episode`,
  `podcast` and `playlist` open the first one there is; `now-playing` starts the first
  unfinished episode muted, pauses it and opens Now Playing.
- `PINEPODS_SEARCH=itunes:some words` searches on opening Search. Scopes: `library`,
  `transcripts`, `people`, `podcastindex`, `itunes`, `youtube`; no words shows Discover.
- `PINEPODS_DEV_DOWNLOAD=3` downloads the first three Feed episodes to this computer
  at startup; `PINEPODS_DEV_PLAY_DOWNLOAD=1` plays the newest download, muted.
- `PINEPODS_DOWNLOADS_TAB=server` opens Downloads on its "On the server" tab.
- `PINEPODS_DEV_OFFLINE=1` starts as if the server were unreachable: the offline
  banner shows, the app opens on Downloads and changes stay in the outbox.
- `PINEPODS_THEME=Nordic` holds the app in a built-in theme (whatever the account
  uses), to check a screen in light and dark themes.
- `PINEPODS_WINDOW=900x600` opens the window at that size, to check narrow layouts.
- A copy signed in through `PINEPODS_SERVER` doesn't save its window place or last
  page, so screenshots don't change how the everyday copy opens. `PINEPODS_PAGE`
  always wins over the remembered page; `podcast`, `episode` and the like open over
  their sidebar page (Podcasts, Feed, …).
- `PINEPODS_PAGE` also takes `inbox`, `notes`, `collections`, `collection` (the first one you made) and
  `person` (id from `PINEPODS_DEV_PERSON`, else 1).
- `PINEPODS_DEV_EPISODE=<id>` picks the episode `episode` and `now-playing` open.
- `PINEPODS_DEV_DIALOG` opens a dialog over that page: `collections` (on `episode`),
  `rename-collection` (on `collection`), `podcast-settings` and `podcast-edit` (on
  `podcast`), `playlist`, `add-link` (`PINEPODS_DEV_LINK=<url>` fills it in), `rewind`
  (`PINEPODS_DEV_SLIDE=<n>` picks the slide), `activity`, `add-user` (on `settings`
  with `PINEPODS_DEV_SETTINGS=users`).
- `PINEPODS_DEV_SELECT=1,2` opens Podcasts with those podcasts picked.
- `PINEPODS_DEV_MINI=1` opens the mini player too.
- `PINEPODS_DEV_BACKGROUND=1` opens the window behind the others.
- `PINEPODS_DEV_SETTINGS` opens Settings on a section: `account`, `appearance`,
  `playback`, `library`, `downloads`, `notifications`, `desktop`, `sharing`,
  `connection`, `sync`, `import-export`, `about`, and for admins `users`, `server`,
  `sign-in`, `ai`, `email`, `tasks`.
- `PINEPODS_DEV_OPML=<file>` previews importing that OPML file when Settings opens on
  `import-export`, without the file picker.
- `PINEPODS_DEV_TAB=transcript` opens the episode page and Now Playing on the
  transcript.
- `PINEPODS_DEV_LOGIN=<server>` opens the sign-in screen for that server, whatever
  session is saved; `PINEPODS_DEV_LOGIN_AS=user:password` also signs in straight
  away, to see an error or the MFA step.
- `PINEPODS_DEV_ACCOUNT=mfa-setup` starts turning on two-factor sign-in when
  Settings opens, to show the QR code. It only asks the server for a new secret;
  nothing changes until a code is confirmed.
- A `pinepods://` link on the command line is opened at start, as below.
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
  one resumes with a range request, or starts over if the file changed meanwhile, and
  unfinished ones carry on at the next start.
  The player plays the file instead of streaming and still reports progress to the
  server. `app/src/downloads.rs` mirrors it for views.
- **Outbox.** Listening progress and played, saved and queue changes go through
  `pinepods_core::outbox`: written to `outbox.json` in the account's downloads
  folder first, sent in order, removed once the server has them. Progress goes to
  `POST /api/data/progress` with when each position was seen, so the server keeps
  the newest one from any device (older servers get the old endpoints). Repeated
  progress for one episode folds into one entry; a change the server refuses is
  dropped, and only that one; an unreachable server is retried with backoff and once
  it's back.
- **Offline.** When the saved session's server doesn't answer within a few seconds,
  the app opens anyway on Downloads. While it runs, `pinepods_core::net::Presence`
  checks the server after a request that didn't get through, and every 15 seconds
  while it's away. A banner shows until it's back. The queue as last seen is kept in
  the downloads `index.json`, so playback goes on with the next downloaded episode.
- **Navigation.** `ui::shell::go(Route::…, window, cx)` opens a page from anywhere;
  the back button and ⌘[ walk back. Now Playing slides over the window
  (⌘⇧P, Esc closes it).
- **Settings.** `ui/pages/settings.rs` lists the sections and draws the chosen one;
  each section is its own view in `ui/pages/settings/`. The server sections show
  only for admins. What they read and change on the server goes through
  `SettingsApi` (`core/src/api/settings.rs`), which every `Api` handle also has;
  what belongs to this computer is `app/src/settings.rs`. OPML files are read by
  `core/src/opml.rs`.
- **Desktop integration.** `app/src/platform` holds the menu bar, the tray icon
  (`tray-icon`; KSNI on Linux, so no GTK), the macOS dock menu, the About window,
  the saved window place and last page (`desktop-window.json`) and the
  single-instance socket. App-wide commands are actions handled there, so they
  work with the window closed; shortcuts are bound in `shell::bind_keys`.
- **Links.** `platform::deep_link` follows `pinepods://podcast/<id>`,
  `pinepods://episode/<id>` (`?youtube=1` for a video) and
  `pinepods://auth/callback?…`, the link the server sends the browser back with after
  an OIDC sign-in. macOS hands links to the running app (`on_open_urls`); on Linux and
  Windows the system starts the app with the link as its argument, and a second
  launch passes it to the running copy through the single-instance socket. Links
  that come before sign-in are opened once the library shows.
- **Signing in.** `pinepods_core::auth::LoginFlow` runs each step: server check,
  password, MFA code, OIDC. OIDC opens the provider in the system browser (providers
  refuse embedded views); the server registers the sign-in with
  `origin_url = pinepods://auth/callback` and sends the browser there with the new
  key, which is checked against the `state` started here. Failures come back as a
  `LoginError` the sign-in screen explains (wrong password, unreachable, not
  PinePods, server older than `MIN_SERVER_VERSION`). The key goes in the keychain,
  as for a password sign-in.
- **Account settings.** `ui/pages/settings_account.rs` (profile, password,
  two-factor sign-in, API keys, sign out, switch server) talks to the server through
  `pinepods_core::auth::Account`, the endpoints the web app's account settings use.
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

- **Keyboard and screen readers.** Tab and Shift-Tab walk the controls (gpui-kit
  buttons show a focus ring and take Enter and Space); in episode lists the arrows
  jump a row. Space plays and pauses when no text field has focus, Esc closes Now
  Playing, dialogs and menus. GPUI reports an AccessKit tree: buttons are named by
  their label, icon-only ones through `ui::Labelled::labelled`. ⌘1–9 open the
  sidebar's pages.
- **Video.** `core/src/video` reads MP4 files itself and decodes with VideoToolbox on
  macOS (H.264, HEVC) and OpenH264 elsewhere (H.264 only, built from source, so it
  needs a C++ compiler). Anything else plays its sound.
- **Audio formats.** `core/src/audio/decode.rs` uses Symphonia, plus libopus (built from
  source, so it needs CMake) for Opus. A file it can't play is named in the player.
- **Streams.** `core/src/audio/hls.rs` plays HLS playlists, recorded or live, with
  MPEG-TS or fragmented MP4 segments.
- **Connection.** `core/src/net` holds the server's second address and custom headers.
  They're in the keychain and go only to the server's own addresses, never to feeds.
- **Log.** `app/src/log_file.rs` also writes the log to `pinepods.log`, without keys;
  Settings, On this computer, shows where.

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
app quits; an AppImage replaces itself; a `.deb` opens in the system's installer. Any
other Linux install only says that there's a new version.
Debug builds don't check. Settings → About has the switch.

CI: `.github/workflows/desktop-ci.yml` (fmt, clippy, tests on all three platforms)
and `desktop-release.yml` (packages for every platform, uploaded to a release with
the manifest).

## Tests

`cargo test --workspace` needs no server. `core/tests/server.rs` checks the calls the
app makes against a real one. It changes and restores data, so only point it at a
throwaway server:

```sh
PINEPODS_SERVER=http://localhost:8040 PINEPODS_API_KEY=... \
  cargo test -p pinepods-core --test server -- --ignored --test-threads=1
```

## Not yet

Reviewing the ads the AI found, matching podcasts to Podcast Index by hand, suggesting
hosts and guests, and making custom themes: use the web app for those.
