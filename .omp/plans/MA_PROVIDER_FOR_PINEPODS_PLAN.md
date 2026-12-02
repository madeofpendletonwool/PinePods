# A PinePods provider for Music Assistant

Written 2026-11-25. Nothing in this plan is started.

## Context

Today the integration runs one way. PinePods holds a WebSocket to Music Assistant (the "bridge", `rust-api/src/services/music_assistant.rs`) and pushes episodes at its players as plain URLs. Music Assistant knows nothing about PinePods: a PinePods episode is a `sound_effect`/`track` with a URL, so MA cannot browse the user's podcasts, cannot resume by itself, will not tempo-shift the episode, and reports nothing back. PinePods has to infer progress from queue events.

On 2026-11-24, in upstream issue #1014, Normanras pointed to Music Assistant's new community provider route: a provider that lives in its own repository and is installed from the [community catalog](https://github.com/music-assistant/community-catalog), built from the [community-provider-template](https://github.com/music-assistant/community-provider-template) with the [provider guide](https://developers.music-assistant.io/building-a-provider/).

A provider is the other half. It makes PinePods a *music source* inside Music Assistant: the user's subscriptions, queue, saved and downloaded episodes appear in MA's own UI, in Home Assistant, and on every MA player, with MA's native resume and speed for podcast episodes, and with progress reported back to PinePods by MA itself.

The two halves fit together. They do not replace each other:

| | Bridge (exists) | Provider (this plan) |
|---|---|---|
| Lives in | PinePods server (Rust) | Music Assistant server (Python) |
| Who starts playback | A PinePods client picks a speaker | Someone browsing in Music Assistant, Home Assistant, a voice assistant |
| What MA plays | A raw URL sent as a track | A `podcast_episode` it resolved itself |
| Resume | PinePods stages the item and starts it at the offset | MA asks the provider for the resume point |
| Progress | PinePods projects it from queue events | MA calls `on_played` on the provider |
| Speed | Not possible (tracks are not tempo-shifted) | MA's own playback speed for episodes |

## Goal and non-goals

Goal: a community provider, `pinepods`, that an MA admin installs from the catalog, signs in to with a PinePods URL and API key, and that then offers the user's PinePods library in Music Assistant with two-way listening progress.

Non-goals:
- No change to how the bridge controls players. It keeps working without the provider.
- No PinePods player provider (PinePods clients as MA speakers).
- No YouTube channels in the first version (they need the server's stream proxy and a separate test).
- Nothing is submitted to the MA core repository. This is a community provider in its own repo.

## What Music Assistant requires

From the template README and MA 2.10.13's providers (`pocketcasts` is the closest model: an account-backed podcast service with resume and `on_played`; `gpodder` and `podcastfeed` are the others):

- A repository created from the template, Apache-2.0 or another open-source licence, Python on the version the server uses, `uv`, a dev container, CI that runs the same checks the catalog runs on each release.
- `pinepods/manifest.json`: `"type": "music"`, `"domain": "pinepods"`, name, description, `codeowners`, `documentation`, `multi_instance: true` (one instance per PinePods user), `provides: ["podcast"]`.
- `pinepods/strings.json` (English texts) and `pinepods/icon.svg`.
- `pinepods/setup_flow.py`: the sign-in. Providers can no longer be added by saving config directly; I hit that while scripting the live test (`config/providers/save` answers "Adding a provider is only possible through the setup flow").
- `pinepods/__init__.py`: a `MusicProvider` subclass.
- The catalog rule: the provider may do what the service's own app does for the user's account, never more, and must be a good client (throttle, cache, no walking the whole catalogue for one user action).
- A GitHub release (tag = version) and the "Submit a provider" issue form. A registry maintainer admits it once; later releases are picked up nightly.

## Design

### Sign-in (setup flow)

Fields: PinePods URL, then either an API key, or username and password (exchanged once for a key with `GET /api/data/get_key`, HTTP Basic, and not stored). Validate with `GET /api/pinepods_check`, then the key with `GET /api/data/get_user` to learn `user_id`. Store URL, API key and `user_id` as the instance's setup values.

Open question for you: should PinePods get a dedicated, revocable key type for Music Assistant, the way podcast-scoped RSS keys exist? A full API key in MA's config is more than the provider needs.

### Provider features and methods

`ProviderFeature.LIBRARY_PODCASTS`, `LIBRARY_PODCASTS_EDIT`, `BROWSE`, `SEARCH`.

| MA method | PinePods call | Notes |
|---|---|---|
| `get_library_podcasts()` | `GET /api/data/return_pods/{user_id}` | Map `podcastid` → item id, name, author, artwork, description, episode count. |
| `get_podcast(id)` | the same list, cached, or `get_podcast_details` | |
| `get_podcast_episodes(id)` | `GET /api/data/podcast_episodes?user_id=&podcast_id=&limit=&offset=` | Page it. Carry `listenduration` and `completed` into `resume_position_ms` / `fully_played` so listings show progress without a call per episode. |
| `get_podcast_episode(id)` | `POST /api/data/get_episode_metadata` | |
| `get_stream_details(id)` | see Streams below | `media_type=PODCAST_EPISODE`, `stream_type=HTTP`, `can_seek`, `allow_seek`, duration. |
| `get_resume_position(id)` | `get_episode_metadata` → `listenduration`, `completed` | Short cache only (tens of seconds): the user may have listened on a phone a minute ago. |
| `on_played(...)` | `POST /api/data/progress`; `POST /api/data/mark_episode_completed` when finished | `/progress` is newest-wins and takes `client`, so MA's reports merge correctly with phone and web. Throttle to one write per 10 s plus pause/stop. |
| `library_add(podcast)` / `library_remove` | `POST /api/data/add_podcast` / `remove_podcast` | Only for podcasts MA found through this provider's search. |
| `search(query)` | `POST /api/data/search_data` | The user's own library first. Podcast Index search through PinePods is a later step. |
| `browse(path)` | see Browse below | |

### Streams

Two cases, the same rule the bridge already uses:

- The episode is downloaded on the PinePods server (or is local media): `"{url}/api/data/stream/{episode_id}?api_key={podcast_rss_key}&user_id={user_id}"`. Use the podcast-scoped RSS key, as the bridge does, not the user's API key: MA hands stream URLs to players. The provider needs a way to get that key. Today only the bridge creates it (`get_or_create_podcast_rss_key`), so this needs a small new endpoint, for example `GET /api/data/podcast_stream_key?podcast_id=`.
- Otherwise: the feed's own enclosure URL (`episodeurl`), fetched by MA directly.

Private feeds that need credentials only work in the first case. Say so in the provider's documentation.

### Browse

Top level folders, each one PinePods call:

- Podcasts (the library)
- Queue — `GET /api/data/get_queued_episodes`
- In progress — episodes with a position and not completed
- Saved — `GET /api/data/saved_episode_list/{user_id}`
- Downloaded — `GET /api/data/download_episode_list`
- Recent episodes — `GET /api/data/return_episodes/{user_id}`
- Playlists — `GET /api/data/get_playlists` (smart and manual)

### The bridge, once the provider exists

When the user has both installed, the bridge can send the provider's URI (`pinepods--<instance>://podcast_episode/<id>`) to `player_queues/play_media` instead of a raw URL. MA then treats it as a real episode: its own resume (one stream start at the offset), speed control, artwork and title from the provider, and progress through `on_played`. The bridge's URL matching, its "remembered episode", and the resume staging become the fallback for users without the provider.

How the bridge learns the provider is there: `config/providers` over the socket it already holds lists provider instances; look for `domain == "pinepods"` whose stored URL matches this server. Add a setting to turn the behaviour off.

This is also the answer to "playback speed is not offered for Music Assistant speakers" in `docs/music-assistant.md`.

## PinePods-side changes the provider needs

Small, and each is useful on its own:

1. A stream-key endpoint (see Streams). Without it only non-downloaded, public episodes play.
2. `ListenClient::parse` should accept `music_assistant`, so listening stats show where the time was spent.
3. Optional: an "in progress" list endpoint, if the home feed call is too heavy for a browse folder.
4. Optional: a scoped key type for Music Assistant (see Sign-in).

All four go upstream as their own small PRs. None depends on the bridge PR.

## Phases

Each phase ends in something that works and can be shown.

**Phase 0 — decisions (you).** Repository home (`brdweb/music-assistant-pinepods`, or under the PinePods org if the maintainer wants it there); licence (Apache-2.0 matches MA; PinePods is GPL-3.0, and the provider only talks to its HTTP API, so either is possible); whether you want it listed as yours or as an official PinePods provider. Ask the maintainer in #1014 before Phase 3.

**Phase 1 — read-only library.** Template → `pinepods`. Setup flow with URL and API key. `get_library_podcasts`, `get_podcast`, `get_podcast_episodes`, `get_podcast_episode`, `get_stream_details` for public enclosures. Tests with the template's `mass` fixture against a recorded PinePods API (`aioresponses`). Done when: podcasts and episodes show in MA and a public episode plays in MA's web player.

**Phase 2 — progress both ways.** `get_resume_position`, `on_played`, completion. Done when: listen in MA to 5:00, open PinePods web, it shows 5:00; listen on the phone to 9:00, start the episode in MA, it starts at 9:00. This is the phase that makes the provider worth installing.

**Phase 3 — downloaded and private episodes.** The stream-key endpoint in PinePods (upstream PR), then the stream URL case in the provider. Done when: a downloaded episode of a credentialed feed plays on a real speaker.

**Phase 4 — browse, search, subscribe.** The folders above, `search`, `library_add`/`library_remove`.

**Phase 5 — release and catalog.** Documentation page, icon, translations file, a `v0.1.0` release, the catalog submission form. Then announce in #1014.

**Phase 6 — bridge uses the provider.** The change described above, in PinePods, behind a setting. Its own upstream PR, after the bridge PR is merged.

## Testing

- Unit: the template's checks plus converters (PinePods JSON → `Podcast`/`PodcastEpisode`) and the progress throttle, against recorded responses.
- Live: the rig from this session already runs a real Music Assistant 2.10.13, two squeezelite speakers on PulseAudio null sinks, a feed server and a PinePods API on one Docker network, and drives both sides from a script (`up.sh`, `ma_live.py`; they are in the session scratchpad and should move into a repository before they are lost). Add a step that installs the provider from a local folder and replays the Phase 2 acceptance through MA's API.
- Version matrix: MA stable and beta channels, as the catalog's nightly test does.

## Risks and open questions

- **Template churn.** The template and the setup-flow API are weeks old (the template's last push was 2026-11-19). Pin the server version in `pyproject.toml` and expect to follow changes for a while.
- **Two writers.** With bridge and provider both active, MA (`on_played`) and the bridge (queue events) could both write progress for one playback. `/progress` is newest-wins, so they converge, but listened time could be counted twice. In Phase 6 the bridge should stop writing history for episodes that MA plays through the provider.
- **Key in MA's config.** See the scoped-key question.
- **Admission.** A registry maintainer decides once whether the provider is accepted. A self-hosted podcast server that the user owns is well inside the rules, but it is their decision.
- **Who maintains it.** The catalog opens an issue against the provider's code owners when a release stops loading. That is an ongoing commitment.

## Suggested first step

Reply in #1014 that the bridge PR is up as a draft and that a provider is planned as the second half, link this outline, and ask the maintainer where the provider repository should live. Phase 1 is small: five read-only methods and a sign-in form.
