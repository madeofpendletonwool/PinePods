"""An example Pinepods plugin: one pretend speaker, with settings and actions in the apps.

It makes no sound. It "plays" by counting seconds, and does everything else a real plugin does:
it reports progress, skips what the user skips and goes on with the next episode.

Needs PINEPODS_URL (such as http://localhost:8040) and PINEPODS_TOKEN.
"""

import asyncio
import json
import logging
import os
import sys
import time
import urllib.error
import urllib.request

from websockets.asyncio.client import connect
from websockets.exceptions import ConnectionClosed, InvalidStatus

SERVER = os.environ.get("PINEPODS_URL", "").rstrip("/")
TOKEN = os.environ.get("PINEPODS_TOKEN", "")
API = f"{SERVER}/api/plugin/v1"

log = logging.getLogger("example")

# What the apps draw. The server stores it, so sending it once at every start is enough.
INTERFACE = {
    "description": "A pretend speaker, to try out plugins with.",
    "settings": [
        {"key": "name", "type": "text", "label": "Speaker name", "placeholder": "Living room",
         "help": "What the speaker is called in the device list.", "required": True, "default": "Example speaker"},
        {"key": "password", "type": "secret", "label": "Speaker password",
         "help": "Any text will do. \"Test connection\" fails without one."},
        {"key": "pace", "type": "number", "label": "Pace", "min": 1, "max": 600, "step": 1, "default": 1,
         "help": "How many seconds of an episode go by in one second. Raise it to get to the end sooner."},
        {"key": "via_server", "type": "toggle", "label": "Get audio through Pinepods", "default": False,
         "help": "For speakers without internet access."},
        {"key": "at_end", "type": "select", "label": "When an episode ends", "default": "next",
         "options": [{"value": "next", "label": "Play the next one"}, {"value": "stop", "label": "Stop"}]},
    ],
    "actions": [
        {"id": "test", "label": "Test connection", "icon": "check", "places": ["settings"]},
        {"id": "play", "label": "Play on the example speaker", "icon": "speaker", "places": ["episode"],
         "confirm": "This stops what the speaker is playing."},
        {"id": "hello", "label": "Say hello", "icon": "bell", "places": ["podcast"]},
    ],
}

CAPABILITIES = ["play", "pause", "stop", "seek", "skip_forward", "skip_back", "set_speed", "play_episode",
                "next", "volume_set", "volume_mute", "sleep_timer"]

ROOMS = [{"value": "kitchen", "label": "Kitchen"}, {"value": "bedroom", "label": "Bedroom"}]
CONTROLS = [
    {"id": "source", "type": "select", "label": "Source", "icon": "tv",
     "options": [{"value": "network", "label": "Network"}, {"value": "line_in", "label": "Line in"}]},
    {"id": "night", "type": "toggle", "label": "Night mode", "icon": "lightbulb"},
    {"id": "bass", "type": "slider", "label": "Bass", "icon": "gear", "min": -10, "max": 10, "step": 1},
    {"id": "group", "type": "multi_select", "label": "Play together with", "icon": "speaker", "options": ROOMS},
    {"id": "chime", "type": "button", "label": "Find speaker", "icon": "bell"},
]


class Refused(Exception):
    """Something that can't be done. `reason` is for the apps, the text for the user."""

    def __init__(self, reason, message=None):
        super().__init__(message or reason)
        self.reason = reason
        self.message = message


async def api(method, path, body=None):
    """Ask the server something, without holding up the socket."""

    def request():
        req = urllib.request.Request(
            API + path, method=method, data=None if body is None else json.dumps(body).encode(),
            headers={"Authorization": f"Bearer {TOKEN}", "Content-Type": "application/json"})
        with urllib.request.urlopen(req, timeout=30) as response:
            return json.load(response)

    return await asyncio.to_thread(request)


async def ask_to_play(episode_id, is_youtube, via_server):
    try:
        return await api("POST", "/playback", {"episode_id": episode_id, "is_youtube": is_youtube, "via_server": via_server})
    except urllib.error.HTTPError as e:
        if e.code in (404, 409, 422):
            raise Refused(json.load(e).get("error", "unplayable")) from e
        raise


class Speaker:
    def __init__(self):
        self.settings = {}
        self.send = None  # set while connected
        self.audio = None  # what /playback said about the episode it has
        self.episode = None
        self.playlist_id = None
        self.anchor = None
        self.position = 0.0
        self.playing = False
        self.speed = 1.0
        self.volume = 30
        self.muted = False
        self.timer = None
        self.controls = {"source": "network", "night": False, "bass": 0, "group": []}
        self.listened = 0.0  # since the last progress update

    # ---- to the server ----

    async def register(self):
        await self.send({"type": "register", "device_id": "speaker", "name": self.settings["name"],
                         "device_type": "speaker", "capabilities": CAPABILITIES, "controls": CONTROLS})

    async def report(self):
        """What the apps see."""
        if not self.send:
            return
        message = {"type": "report", "device_id": "speaker", "episode_id": 0, "volume_level": self.volume,
                   "volume_muted": self.muted, "controls": self.controls}
        if self.audio:
            message |= {"episode_id": self.episode["episode_id"], "is_youtube": self.episode["is_youtube"],
                        "position_sec": self.position, "duration_sec": self.audio["duration"],
                        "playing": self.playing, "speed": self.speed}
            if self.timer:
                message["sleep_timer"] = self.timer
        await self.send(message)

    async def progress(self, **extra):
        """Save how far the user got. A real plugin keeps these and tries again when it fails."""
        if not self.audio:
            return
        listened, self.listened = self.listened, 0.0
        now = int(time.time() * 1000)
        update = {**self.episode, "position": self.position, "at": now, "listened": listened, **extra}
        try:
            await api("POST", "/progress", {"sent_at": now, "client": "speaker", "updates": [update]})
        except OSError as e:
            log.warning("Saving progress failed: %s", e)

    # ---- playing ----

    async def play_episode(self, episode_id, is_youtube=False, position=None, playlist_id=None, from_next=False):
        audio = await ask_to_play(episode_id, is_youtube, self.settings["via_server"])
        await self.progress()
        # A real speaker is given this address. It's a secret when it's a path, so it isn't logged.
        address = audio["url"] or SERVER + audio["path"]
        log.info("Playing %r from %s", audio["title"], audio["url"] or "the server")
        assert address
        self.audio = audio
        self.episode = {"episode_id": episode_id, "is_youtube": is_youtube}
        self.playlist_id = playlist_id
        if not from_next:
            self.anchor = None
        self.position = audio["resume"] if position is None else max(0.0, position)
        self.speed = audio["speed"]
        self.playing = True
        await self.report()
        await self.progress(started=True, from_next=from_next, playlist_id=playlist_id)

    async def play_next(self, skip):
        """Go on as Pinepods would, passing over what can't be played."""
        if not self.audio:
            raise Refused("nothing_next")
        passed_over = []
        while len(passed_over) < 20:
            following = await api("POST", "/next", {**self.episode, "playlist_id": self.playlist_id, "skip": skip,
                                                    "anchor": self.anchor, "passed_over": passed_over})
            if not following:
                break
            try:
                await self.play_episode(following["episode_id"], following["is_youtube"],
                                        playlist_id=following["playlist_id"], from_next=True)
                self.anchor = following["anchor"]
                return
            except Refused:
                passed_over.append({"episode_id": following["episode_id"], "is_youtube": following["is_youtube"]})
        raise Refused("nothing_next")

    async def stop(self):
        await self.progress()
        self.audio = self.timer = None
        self.playing = False
        await self.report()

    async def pause(self):
        self.playing = False
        await self.report()
        await self.progress()

    async def seek(self, position):
        self.position = min(max(0.0, position), self.audio["duration"] or position)
        await self.report()
        await self.progress()

    async def ended(self):
        await self.progress(finished=True)
        last = False
        if self.timer and self.timer["mode"] == "end_of_episode":
            last = True
        elif self.timer and self.timer["mode"] == "episodes":
            self.timer["left"] -= 1
            last = self.timer["left"] <= 0
        try:
            if last or self.settings["at_end"] == "stop":
                raise Refused("nothing_next")
            await self.play_next(skip=False)
        except Refused:
            self.audio = self.timer = None
            self.playing = False
            await self.report()

    async def run(self):
        """Pretend to play."""
        reported = saved = then = time.monotonic()
        while True:
            await asyncio.sleep(0.5)
            now = time.monotonic()
            passed, then = now - then, now
            if not self.playing:
                continue
            try:
                passed *= self.settings["pace"]
                self.listened += passed
                self.position += passed * self.speed
                for skip in self.audio["skips"]:
                    # Ads timed on another copy may be somewhere else in this one.
                    if skip["start"] <= self.position < skip["end"] and not (skip["ad"] and self.audio["ads_from_length"]):
                        self.position = skip["end"]
                if self.timer and self.timer["mode"] == "minutes" and time.time() >= self.timer["ends_at"]:
                    self.timer = None
                    await self.pause()
                elif self.position >= (self.audio["duration"] or 600) - self.audio["end_skip"]:
                    await self.ended()
                    reported = saved = now
                if now - reported >= 5:
                    reported = now
                    await self.report()
                if now - saved >= 15:
                    saved = now
                    await self.progress()
            except (OSError, ConnectionClosed) as e:
                log.warning("Playing went wrong: %s", e)

    # ---- from the user ----

    async def command(self, action, args):
        if action == "play_episode":
            await self.play_episode(args["episode_id"], args.get("is_youtube", False), args.get("position_sec"), args.get("playlist_id"))
        elif action == "volume_set":
            self.volume = min(max(0, args["volume_level"]), 100)
            await self.report()
        elif action == "volume_mute":
            self.muted = bool(args["muted"])
            await self.report()
        elif action == "control":
            # The server checked these.
            if args["id"] == "chime":
                log.info("Ding dong!")
            else:
                self.controls[args["id"]] = args["value"]
                await self.report()
        elif not self.audio:
            raise Refused("refused")
        elif action == "play":
            self.playing = True
            await self.report()
        elif action == "pause":
            await self.pause()
        elif action == "stop":
            await self.stop()
        elif action == "next":
            await self.play_next(skip=True)
        elif action == "seek":
            await self.seek(args["position_sec"])
        elif action == "skip_forward":
            await self.seek(self.position + args.get("seconds", 30))
        elif action == "skip_back":
            await self.seek(self.position - args.get("seconds", 15))
        elif action == "set_speed":
            self.speed = min(max(0.5, args["speed"]), 3.0)
            await self.report()
        elif action == "sleep_timer":
            self.timer = {
                "off": lambda: None,
                "minutes": lambda: {"mode": "minutes", "ends_at": int(time.time() + args["minutes"] * 60)},
                "end_of_episode": lambda: {"mode": "end_of_episode"},
                "episodes": lambda: {"mode": "episodes", "left": args["episodes"]},
            }[args["mode"]]()
            await self.report()
        else:
            raise Refused("refused")

    async def action(self, action, target):
        """Returns what to tell the user."""
        if action == "test":
            if not self.settings["password"]:
                raise Refused("refused", "The speaker wants a password")
            return f"Connected to {self.settings['name']}"
        if action == "play":
            await self.play_episode(target["episode_id"], target["is_youtube"])
            return f"Playing \"{target['title']}\" on {self.settings['name']}"
        if action == "hello":
            # Addresses are only there for public feeds.
            return f"Hello from {target['title']}, {target['feed_url'] or 'which is private'}"
        raise Refused("refused")

    async def read_settings(self):
        self.settings = (await api("GET", "/settings"))["values"]
        ready = bool(self.settings["password"])
        await api("PUT", "/status", {"state": "ok", "text": "Ready to play"} if ready
                  else {"state": "warning", "text": "Enter a password to finish setting up"})

    async def handle(self, message):
        kind = message["type"]
        if kind in ("command", "action"):
            result = {"type": "result", "cmd_id": message["cmd_id"], "ok": True}
            try:
                if kind == "command":
                    await self.command(message["action"], message["args"])
                else:
                    result["message"] = await self.action(message["action"], message["target"])
            except Refused as e:
                result |= {"ok": False, "reason": e.reason, "message": e.message}
            except (KeyError, TypeError, ValueError):
                # Args come from the user's app as they are.
                result |= {"ok": False, "reason": "refused"}
            except OSError as e:
                log.warning("Pinepods can't be reached: %s", e)
                result |= {"ok": False, "reason": "refused"}
            await self.send(result)
        elif kind == "settings_changed":
            log.info("The settings changed")
            await self.read_settings()
            await self.register()
        elif kind == "error":
            log.error("The server didn't like something: %s", message)


async def main():
    speaker = Speaker()
    playing = asyncio.create_task(speaker.run())
    address = SERVER.replace("http", "ws", 1) + "/ws/api/plugin/connect"
    wait = 1
    while True:
        try:
            async with connect(address, additional_headers={"Authorization": f"Bearer {TOKEN}"}) as socket:

                async def send(message):
                    await socket.send(json.dumps(message))

                # Now that the socket is open no change can be missed.
                await api("PUT", "/interface", INTERFACE)
                await speaker.read_settings()
                speaker.send = send
                await speaker.register()
                await speaker.report()
                log.info("Connected")
                wait = 1
                async for message in socket:
                    await speaker.handle(json.loads(message))
        except ConnectionClosed:
            pass
        except InvalidStatus as e:
            if e.response.status_code == 401:
                sys.exit("The token isn't valid (any more)")
            log.warning("Refused: %s. The token needs every scope, and plugins have to be on", e)
            wait = 60
        except OSError as e:
            # urllib's errors are these too.
            log.warning("Can't connect: %s", e)
        finally:
            speaker.send = None
        if playing.done():
            playing.result()
        if "socket" in locals() and socket.close_code == 4000:
            sys.exit("Another program connected with this token")
        await asyncio.sleep(wait)
        wait = min(wait * 2, 60)


if __name__ == "__main__":
    logging.basicConfig(level=logging.INFO, format="%(asctime)s %(message)s")
    if not SERVER.startswith("http") or not TOKEN:
        sys.exit("Set PINEPODS_URL and PINEPODS_TOKEN")
    try:
        asyncio.run(main())
    except KeyboardInterrupt:
        pass
