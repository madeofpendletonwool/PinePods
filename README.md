<p align="center">
  <img width="240" src="./images/logo1024square.png" alt="PinePods logo">
</p>

<h1 align="center">PinePods :evergreen_tree:</h1>

<p align="center">
  <em>A forest of podcasts, rooted in the spirit of self-hosting.</em>
</p>

<p align="center">
  <a href="https://discord.gg/bKzHRa4GNc"><img src="https://img.shields.io/badge/discord-join%20chat-5B5EA6" alt="Discord"></a>
  <a href="https://matrix.to/#/#pinepods:matrix.org"><img src="https://matrix.to/img/matrix-badge.svg" alt="Chat on Matrix"></a>
  <a href="https://github.com/madeofpendletonwool/PinePods/actions"><img src="https://github.com/madeofpendletonwool/PinePods/actions/workflows/docker-publish.yml/badge.svg" alt="Docker Container Build"></a>
  <a href="https://github.com/madeofpendletonwool/PinePods/releases"><img src="https://img.shields.io/github/v/release/madeofpendletonwool/pinepods" alt="GitHub Release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPLv3-blue" alt="License"></a>
</p>

<p align="center">
  <a href="https://flathub.org/apps/com.gooseberrydevelopment.pinepods"><img src="https://flathub.org/api/badge?locale=en" alt="Get it on Flathub" height="50"></a>
  <a href="https://apps.apple.com/us/app/pinepods/id6751441116"><img src="./images/Download_on_the_App_Store_Badge_US-UK_RGB_blk_092917.svg" alt="Download on the App Store" height="50"></a>
  <a href="https://play.google.com/store/apps/details?id=com.gooseberrydevelopment.pinepods"><img src="https://play.google.com/intl/en_us/badges/static/images/badges/en_badge_web_generic.png" alt="Get it on Google Play" height="50"></a>
  <a href="https://apt.izzysoft.de/fdroid/index/apk/com.gooseberrydevelopment.pinepods"><img src="https://gitlab.com/IzzyOnDroid/repo/-/raw/master/assets/IzzyOnDroid.png" alt="Get it on IzzyOnDroid" height="50"></a>
  <a href="https://apps.obtainium.imranr.dev/redirect?r=obtainium://app/%7B%22id%22%3A%22com.gooseberrydevelopment.pinepods%22%2C%22url%22%3A%22https%3A//github.com/madeofpendletonwool/PinePods%22%2C%22author%22%3A%22madeofpendletonwool%22%2C%22name%22%3A%22PinePods%22%2C%22installerUrl%22%3A%22https%3A//github.com/madeofpendletonwool/PinePods/releases/latest%22%7D"><img src="./images/badge_obtainium.png" alt="Get it on Obtainium" height="50"></a>
</p>

<p align="center">
  <img src="./images/screenshots/homepage.webp" alt="PinePods home screen" width="900">
</p>

---

## What is PinePods?

**PinePods is a complete, self-hosted podcast management system written in Rust.**

You run one server, your whole household connects to it, and your subscriptions,
history, queue, downloads, and settings follow you from device to device — because
everything lives in your own database. Listen in the browser, on the desktop, on
your phone, in the car, or even from the terminal.

- :house: **Self-hosted & open source** — your podcasts and listening data stay on
  your hardware (SQLite, PostgreSQL, or MySQL/MariaDB).
- :busts_in_silhouette: **Multi-user** — one instance serves your whole family, each
  with their own library, stats, and settings.
- :iphone: **Native apps everywhere** — web, Linux, Windows, macOS, Android, and iOS,
  plus a terminal client.
- :twisted_rightwards_arrows: **Bring your own apps** — a built-in gpodder-compatible
  sync server lets you keep using AntennaPod and friends alongside PinePods.
- :globe_with_meridians: **Speaks your language** — translated into 39 languages by
  the community.

> :point_right: Want the full story, deep configuration, and tutorials? Head to the
> **[documentation site](https://www.pinepods.online/)**.

## Highlights

| | |
|---|---|
| :headphones: **Listen** | Audio **and video** podcasts and YouTube channels, chapters, transcripts, variable speed, silence trimming, a sleep timer, and a queue shared by all your devices. |
| :inbox_tray: **Keep up** | A feed of everything new, an **Inbox** with **labels** for deciding what to hear next, **smart playlists**, **collections**, favorites, and **auto-download** per podcast. |
| :mag: **Discover** | Search **Podcast Index, iTunes, and YouTube**, browse what's trending, **listen without subscribing**, search your library and **inside transcripts**, and follow **hosts and guests** via [PodPeopleDB](https://podpeopledb.com). |
| :twisted_rightwards_arrows: **Sync & apps** | Web, desktop, and mobile apps with **CarPlay** and **Android Auto**, the **Firewood** terminal client, playback you can **send to another device**, and a built-in **gpodder server** for AntennaPod and others. |
| :sparkles: **Optional AI** | Make transcripts and **skip ads**, on your own hardware or a service you choose. Off until you set it up. |
| :bar_chart: **Look back** | Detailed listening **statistics**, and **Rewind**, a story of your month or year. |
| :file_folder: **Keep it** | Server downloads, **local podcasts** from a folder of audio, scheduled backups, OPML import/export, RSS feeds of your library, and shareable episode links. |
| :art: **Make it yours** | 25 themes plus a **custom theme creator**, notifications through ntfy, Gotify, or HTTP, **OIDC / SSO**, **MFA**, and **39 languages**. |

See the [full feature list](https://www.pinepods.online/docs/intro) in the docs.

## Screenshots :camera:

<p align="center"><strong>Browse your whole library and dig into any show</strong></p>
<p align="center">
  <img width="49%" src="./images/screenshots/podcasts.webp" alt="Podcast library grid">
  <img width="49%" src="./images/screenshots/podcast-page.webp" alt="A podcast's page with its hosts and guests">
</p>

<p align="center"><strong>Every new episode in one feed, or sort through them in the Inbox</strong></p>
<p align="center">
  <img width="49%" src="./images/screenshots/feed.webp" alt="Episode feed">
  <img width="49%" src="./images/screenshots/inbox.webp" alt="Inbox with label filters">
</p>

<p align="center"><strong>Episode pages with show notes, chapters, people, and transcripts</strong></p>
<p align="center">
  <img width="49%" src="./images/screenshots/episode-chapters.webp" alt="Chapters on an episode page">
  <img width="49%" src="./images/screenshots/episode-transcript.webp" alt="Transcript on an episode page">
</p>

<p align="center"><strong>Full-screen audio and video</strong></p>
<p align="center">
  <img width="49%" src="./images/screenshots/player.webp" alt="Full-screen audio player">
  <img width="49%" src="./images/screenshots/video-player.webp" alt="Video player">
</p>

<p align="center"><strong>A queue that's always at hand, and new shows to try</strong></p>
<p align="center">
  <img width="49%" src="./images/screenshots/queue.webp" alt="Queue side panel">
  <img width="49%" src="./images/screenshots/discover.webp" alt="Discover page">
</p>

<p align="center"><strong>Your listening in numbers, and 25 themes</strong></p>
<p align="center">
  <img width="49%" src="./images/screenshots/statistics.webp" alt="Statistics page">
  <img width="49%" src="./images/screenshots/themes.webp" alt="Theme picker">
</p>

<p align="center"><strong>Mobile apps for iOS & Android, with CarPlay and Android Auto</strong></p>
<p align="center">
  <img width="260" src="./images/screenshots/mobile-home.webp" alt="Mobile home">
  <img width="260" src="./images/screenshots/mobile-episode.webp" alt="Mobile episode page">
  <img width="260" src="./images/screenshots/mobile-player.webp" alt="Mobile player">
</p>

<p align="center"><strong>Firewood, for the terminal</strong></p>
<p align="center">
  <img width="800" src="./images/screenshots/firewood.webp" alt="The feed in Firewood">
</p>

## Try it out! :zap:

There's a public demo at **[try.pinepods.online](https://try.pinepods.online)**. Press
**Try the demo** to get your own temporary account, already subscribed to a few podcasts.
It's deleted after two hours, so run your own server for real use.

## Quick Start :rocket:

There are two ways to run the server:

- **Easiest: one container.** SQLite and the cache live inside the Pinepods container, so a
  single `docker run` is the whole install. Great for trying Pinepods out or for a household.
- **Production: PostgreSQL and Valkey.** The recommended setup for a server people rely on:
  many users, busy libraries, several instances sharing a database, standard PostgreSQL
  backups and tooling. MySQL/MariaDB works too.

Not sure which? See
[Choosing a Database and Cache](https://www.pinepods.online/docs/choosing-a-setup).

### Easiest: one container

```bash
docker run -d -p 8040:8040 -v /home/user/pinepods/data:/opt/pinepods/data madeofpendletonwool/pinepods:latest
```

Open http://localhost:8040 and create the admin account. The volume keeps the database; add
`-v /home/user/pinepods/downloads:/opt/pinepods/downloads` (and `.../backups`) to keep
downloads and backups too. See
[docker-compose-sqlite](deployment/docker/compose-files/docker-compose-sqlite/docker-compose.yml)
for the same thing as a compose file. Outgrow it later and you can
[move to PostgreSQL or MariaDB](https://www.pinepods.online/docs/tutorial-basics/Backup-Restore#moving-from-sqlite-to-postgresql-or-mariadb)
with your data (or [the other way](https://www.pinepods.online/docs/tutorial-basics/Backup-Restore#moving-to-sqlite)).

### Production: PostgreSQL and Valkey

Run PostgreSQL (or MySQL/MariaDB) with a Valkey or Redis server. The API connects to
Valkey/Redis before it starts listening. Create a `docker-compose.yml`:

```yaml
services:
  db:
    container_name: db
    image: postgres:18
    environment:
      POSTGRES_DB: pinepods_database
      POSTGRES_USER: postgres
      POSTGRES_PASSWORD: myS3curepass
      PGDATA: /var/lib/pgdata/pgdata
    volumes:
      - /home/user/pinepods/pgdata:/var/lib/pgdata
    restart: always

  valkey:
    image: valkey/valkey:8-alpine
    restart: always

  pinepods:
    image: madeofpendletonwool/pinepods:latest
    ports:
      - "8040:8040"
    environment:
      # Basic server info
      SEARCH_API_URL: 'https://search.pinepods.online/api/search'
      PEOPLE_API_URL: 'https://people.pinepods.online'
      # Set to false to never contact the search service (add podcasts by feed URL)
      # or PodPeopleDB (people added by hand stay on this server).
      # SEARCH_ENABLED: 'false'
      # PEOPLE_ENABLED: 'false'
      # SponsorBlock is only contacted once a user turns it on; false rules it out.
      # SPONSORBLOCK_ENABLED: 'false'
      HOSTNAME: 'http://localhost:8040'
      # Database
      DB_TYPE: postgresql
      DB_HOST: db
      DB_PORT: 5432
      DB_USER: postgres
      DB_PASSWORD: myS3curepass
      DB_NAME: pinepods_database
      # Valkey cache
      VALKEY_HOST: valkey
      VALKEY_PORT: 6379
      DEBUG_MODE: false
      # Run as your host user so downloads stay accessible (optional)
      PUID: ${UID:-911}
      PGID: ${GID:-911}
      # Local timezone (optional, used for logs)
      TZ: "America/New_York"
    volumes:
      - /home/user/pinepods/downloads:/opt/pinepods/downloads
      - /home/user/pinepods/backups:/opt/pinepods/backups
    restart: always
    depends_on:
      - db
      - valkey
```

For an external Valkey/Redis server, set `VALKEY_HOST` and `VALKEY_PORT` on the
`pinepods` service to an address it can reach. Set `VALKEY_PASSWORD` if the server
requires password authentication, and `VALKEY_USERNAME` if it uses a named user.
Remove the local `valkey` service and its `depends_on` entry when using an
external server.

If Valkey/Redis is unavailable at startup, the API cannot start. Nginx can return
`502` for API requests, including `/api/health`, while the web page still loads. Check
the Valkey/Redis service and its connection settings if you encounter this.

Then start it:

```bash
sudo docker compose up -d
```

Open `http://localhost:8040` and you'll be prompted to create your first admin
account. That's it — you're up.

> :information_source: **On PostgreSQL 18 / upgrading from 17.** New installs default to
> `postgres:18` and need no special steps. Two things to know when moving an existing
> install to 18:
>
> - **Data isn't auto-migrated across major versions.** `postgres:18` won't start
>   against a data directory created by 17 (`FATAL: database files are incompatible with
>   server`). Your data is safe — run `deployment/docker/upgrade-postgres.sh` (takes a
>   backup, then upgrades in place) or follow the
>   [Upgrading PostgreSQL](https://www.pinepods.online/docs/Troubleshooting/PostgresMajorUpgrade)
>   guide. Back up first — the upgrade is one-way.
> - **The `postgres:18` image moved its data dir and `VOLUME`.** Bind-mounting to the
>   old `/var/lib/postgresql/data` can fail on some Linux/overlay2 hosts with
>   `change mount propagation through procfd ... no such file or directory`. The compose
>   above avoids this by mounting at `/var/lib/pgdata`, outside the image's `VOLUME`;
>   use that same pattern when you upgrade. See
>   [docker-library/postgres#1363](https://github.com/docker-library/postgres/issues/1363).

**Need more?** Helm/Kubernetes, MySQL/MariaDB, admin bootstrap vars, the self-hosted
search API, timezone tuning, PUID/PGID, and OIDC are all covered in the docs:

- :whale: **[Full server install guide](https://www.pinepods.online/docs/intro)**
- :anchor: **Helm chart** — `helm repo add pinepods http://helm.pinepods.online`
- :mag: **[Self-hosting the search API](https://www.pinepods.online/docs/API/search_api)**
- :closed_lock_with_key: **[OIDC / SSO setup](https://www.pinepods.online/docs/tutorial-extras/OIDC-setup)**

## Clients

Run the server, then connect any client by pointing it at your server URL and signing
in. The web client is served by the server itself — the rest are optional native apps.

| Platform | How to get it | Notes |
|---|---|---|
| :globe_with_meridians: **Web** | Built in — browse to your server's port | No install needed |
| :penguin: **Linux** | [Flathub](https://flathub.org/apps/com.gooseberrydevelopment.pinepods), [AUR](https://aur.archlinux.org/packages/pinepods) (`paru -S pinepods`), or AppImage / `.deb` / `.rpm` on [Releases](https://github.com/madeofpendletonwool/PinePods/releases) | Flatpak recommended |
| :window: **Windows** | `.exe` or `.msi` installer on [Releases](https://github.com/madeofpendletonwool/PinePods/releases) | |
| :apple: **macOS** | `.dmg` on [Releases](https://github.com/madeofpendletonwool/PinePods/releases) | Apple Silicon |
| :iphone: **iOS** | [App Store](https://apps.apple.com/us/app/pinepods/id6751441116) | CarPlay supported |
| :robot: **Android** | [Google Play](https://play.google.com/store/apps/details?id=com.gooseberrydevelopment.pinepods), [IzzyOnDroid](https://apt.izzysoft.de/fdroid/index/apk/com.gooseberrydevelopment.pinepods), or [Obtainium](https://github.com/madeofpendletonwool/PinePods/releases) | Android Auto supported |
| :computer: **Terminal** | [Pinepods Firewood](https://github.com/madeofpendletonwool/pinepods-firewood) (CLI) | |

ARM devices — including 64-bit Raspberry Pis — are fully supported; the `latest` tag
auto-pulls the right architecture. Client setup details live in the
[clients docs](https://www.pinepods.online/docs/tutorial-basics/clients).

## Ecosystem

**PodPeopleDB** — A community database that supplements podcast *person* tags so you
can follow hosts across every show they appear on, even when a feed doesn't publish
host info. Use the hosted instance at [podpeopledb.com](https://podpeopledb.com) or
[self-host your own](https://podpeopledb.com/docs/self-host).
[Repo](https://github.com/madeofpendletonwool/podpeople-db) ·
[Why it exists](https://www.pinepods.online/blog).

**Pinepods Firewood** — A terminal-only client for enjoying your podcasts from the
comfort of the command line.
[Check it out](https://github.com/madeofpendletonwool/pinepods-firewood).

**Helm chart** — Deploy on Kubernetes with `helm repo add pinepods
http://helm.pinepods.online`. See the [install docs](https://www.pinepods.online/docs/intro)
for values.

## Docs & Community

- :books: **Documentation:** [pinepods.online](https://www.pinepods.online/)
- :speech_balloon: **Discord:** [join the chat](https://discord.gg/bKzHRa4GNc)
- :speech_balloon: **Matrix:** [#pinepods:matrix.org](https://matrix.to/#/#pinepods:matrix.org)
- :memo: **Blog:** [pinepods.online/blog](https://www.pinepods.online/blog)
- :earth_africa: **Translate PinePods:** contribute on
  [Weblate](https://hosted.weblate.org) — 39 languages and counting.
- :bug: **Issues & contributing:** see [CONTRIBUTING.md](CONTRIBUTING.md) and the
  [issue tracker](https://github.com/madeofpendletonwool/PinePods/issues).

## Credits & Licensing

PinePods is an open-source podcast player developed by **Gooseberry Development** and
licensed under the **GNU General Public License v3.0 (GPL-3.0)**.

The mobile app includes code adapted from the excellent
[Anytime Podcast Player](https://github.com/amugofjava/anytime_podcast_player) by Ben
Hills.

> **Anytime Podcast Player** — © 2020 Ben Hills and contributors, licensed under the
> BSD 3-Clause License. Affected files retain the original BSD license and attribution
> at the top; see `LICENSE.ben_hills` in the `mobile/` directory. Huge thanks to Ben
> Hills for open-sourcing Anytime — it accelerated PinePods' mobile development
> enormously.

The web player bundles [hls.js](https://github.com/video-dev/hls.js) (Apache License 2.0, see
`web/static/hls/LICENSE`) to play HLS streams.

ARM container images are made possible by [Runs-On](https://runs-on.com).
