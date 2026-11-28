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

## How it fits together

- **Async.** The core runs on Tokio; GPUI has its own executors. `runtime::spawn`
  runs a future on Tokio and returns something any GPUI task can await.
- **Player state.** `ui::player::Player` mirrors the core player's state on the UI
  thread; views observe it.
- **Cover art.** `img(url)` loads through `images::ArtClient`, which answers from
  the core's art cache: the server's image proxy, shrunk covers, on disk.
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
- **Icons.** `icons::Ph` names Phosphor icons. gpui-kit's own Lucide icons inside
  components are redrawn as their Phosphor twins by an icon resolver.
- **Translations.** `t(cx, "nav.home")`, `tf(cx, "common.episode_count", &[("count", &n)])`.
  Blank or missing strings fall back to English. Add a string to `en.json`, run the
  seed script, and translate the rest in each language file.

## Upgrading GPUI

`gpui-kit` is pinned exactly and pins its own GPUI snapshot, so the version in
`app/Cargo.toml` is the one dial. gpui-kit releases roughly weekly.

## Not yet

Video (YouTube episodes play as audio only), collections, packaging and updates.
