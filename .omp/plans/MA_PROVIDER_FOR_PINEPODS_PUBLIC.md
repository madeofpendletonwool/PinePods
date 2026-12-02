# A PinePods provider for Music Assistant (outline)

Nothing here is built yet. This is the plan I'd follow, for comment.

## Why

#1160 runs one way: PinePods connects to Music Assistant and pushes episodes at its players as plain URLs. Music Assistant knows nothing about PinePods, so it can't browse your podcasts, can't resume by itself, won't change playback speed (it only does that for podcast episodes and audiobooks, and these arrive as tracks), and reports nothing back. PinePods has to work out progress from queue events.

A provider is the other half. It makes PinePods a music source inside Music Assistant: subscriptions, queue, saved and downloaded episodes show up in MA's own UI, in Home Assistant and on every MA player, with MA's native resume and speed, and MA reports progress back to PinePods itself.

The two fit together. Neither replaces the other.

| | Bridge (#1160) | Provider (this outline) |
|---|---|---|
| Lives in | PinePods server (Rust) | Music Assistant server (Python) |
| Who starts playback | A PinePods client picks a speaker | Someone browsing in MA, Home Assistant, a voice assistant |
| What MA plays | A URL sent as a track | A podcast episode it resolved itself |
| Resume | PinePods starts the item at the offset | MA asks the provider for the resume point |
| Progress | PinePods reads it from queue events | MA calls `on_played` on the provider |
| Speed | Not possible | MA's own speed control |

## What it would be

A community provider with the domain `pinepods`, in its own repository, built from the [community-provider-template](https://github.com/music-assistant/community-provider-template) and installed from the [community catalog](https://github.com/music-assistant/community-catalog). One instance per PinePods user. Sign-in is a PinePods URL and an API key.

Not in scope: PinePods clients as MA speakers, YouTube channels in the first version, and anything in the MA core repository.

## How it maps to the PinePods API

MA's `pocketcasts` provider is the closest model: an account-backed podcast service with resume and `on_played`.

| MA method | PinePods call |
|---|---|
| `get_library_podcasts` | `GET /api/data/return_pods/{user_id}` |
| `get_podcast_episodes` | `GET /api/data/podcast_episodes` (paged; carries `listenduration` and `completed`, so listings show progress without a call per episode) |
| `get_podcast_episode` | `POST /api/data/get_episode_metadata` |
| `get_resume_position` | the same call, cached for seconds only |
| `on_played` | `POST /api/data/progress`, and `POST /api/data/mark_episode_completed` at the end |
| `library_add` / `library_remove` | `POST /api/data/add_podcast` / `remove_podcast` |
| `search` | `POST /api/data/search_data` |
| `browse` | Podcasts, Queue (`get_queued_episodes`), In progress, Saved (`saved_episode_list`), Downloaded (`download_episode_list`), Recent (`return_episodes`), Playlists (`get_playlists`) |

`/api/data/progress` is newest-wins, so MA's reports merge correctly with what the phone and web apps send.

**Streams.** The same rule the bridge uses. An episode downloaded on the PinePods server is fetched from `/api/data/stream/{id}` with a podcast-scoped RSS key, not the user's API key, because MA hands stream URLs to players. Anything else is played from the feed's own enclosure URL. Feeds that need a username and password therefore only work once downloaded.

## What PinePods would need

All small, each its own PR, none depending on #1160:

1. An endpoint that returns the podcast-scoped stream key. Today only the bridge can create one. Without it, only public episodes that aren't downloaded would play.
2. `music_assistant` accepted as a listening client, so stats show where the time was spent.
3. Maybe an "in progress" list endpoint, if the existing calls are too heavy for a browse folder.
4. Maybe a scoped, revocable key type for Music Assistant. A full API key in MA's config is more than the provider needs.

## Phases

1. **Read-only library.** Sign-in, podcasts, episodes, and playing a public episode in MA's web player.
2. **Progress both ways.** Listen in MA to 5:00 and PinePods shows 5:00; listen on the phone to 9:00 and MA starts at 9:00. This is the phase that makes it worth installing.
3. **Downloaded and private episodes.** Needs the stream-key endpoint.
4. **Browse, search, subscribe.**
5. **Release and catalog submission.** Docs page, icon, a tagged release, the catalog's submission form.
6. **The bridge uses the provider.** When both are installed, the bridge sends MA the provider's episode URI instead of a raw URL. MA then treats it as a real episode: its own resume, speed control, artwork, and progress through `on_played`. The current URL path stays as the fallback for people without the provider.

## Testing

- The template's own checks, plus unit tests for the converters and the progress throttle against recorded PinePods responses.
- A live rig: a real Music Assistant 2.10.13, two squeezelite players, a feed server and a PinePods API on one Docker network, driven by a script. I built it to test #1160 (it's in my fork under `rust-api/tests/live/music-assistant/`) and would extend it to install the provider and replay the phase 2 check through MA's API.

## Open questions

- **Where does the repository live?** Mine, or under the PinePods org?
- **Licence.** Apache-2.0 matches Music Assistant. PinePods is GPL-3.0, and the provider only talks to its HTTP API, so either works.
- **Template churn.** The template and MA's setup-flow API are only weeks old, so expect to follow changes for a while.
- **Two writers.** With bridge and provider both active, both could write progress for one playback. Positions converge because progress is newest-wins, but listened time could be counted twice, so in phase 6 the bridge should stop writing history for episodes MA plays through the provider.
- **Maintenance.** The catalog opens an issue against the provider's code owners when a release stops loading. That's an ongoing commitment.
