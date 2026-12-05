"""Home Assistant: an OpenStreamHub plugin for Home Assistant's REST API, using only the Python standard library.

Action "entity" (bind it to a key's Press, a knob's or the dial's turn, or a roller):
- a press toggles the entity, or runs it: a scene or script starts, a button is pressed, a lock locks or unlocks,
  a media player plays or pauses, a cover opens or closes, and most other entities toggle,
- turning changes it by `step` percent: a light's brightness, a media player's volume, a cover's position, a fan's
  speed, an input number, a thermostat's target (by its own step),
and its key shows the entity's state: on or off with the light's colour, the value of a sensor, or that it cannot be
reached. With "events": true, a knob or dial bound by its turn also hears its press, which toggles.

Action "service": calls any Home Assistant service, with an optional entity and JSON data.

Conditions "is_on" and "state_is": whether an entity is on, or in a given state.

The address and the long-lived access token are both secrets: set once in Settings > Plugins, kept in the macOS Keychain
by the app, and shared by every key. The address is a secret too so that a profile cannot name another server and have
the token sent there. The app sends secrets only with an invoke or a check, never with `appear` or an input event, so
the plugin learns the server at the first press or check and keeps it in memory only; until then its keys ask for one
press.

Fields it does not know, in any message, are ignored: newer apps may add some.
"""

import atexit
import base64
import collections
import json
import os
import re
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.parse
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
OSASCRIPT = "/usr/bin/osascript"
MAX_IMAGE = 32 * 1024  # the app refuses a larger set_image
MAX_DIAL_IMAGE = 40 * 1024  # the same on the dial screen
DIAL_MODULE = "m131e"
KNOB_MODULE = "m003k"
MAX_RESPONSE = 1024 * 1024  # an entity's state is small; more is refused
MAX_LIST_RESPONSE = 16 * 1024 * 1024  # every entity's state, read only for the editor's suggestions
MAX_SUGGESTIONS = 500  # the app keeps at most 500
MAX_LINE = 64 * 1024  # the longest line the app takes
LOOKUP_WAIT_SECONDS = 3.0  # how long a lookup just after the start waits for the app's secrets
REQUEST_SECONDS = 5.0
CHECK_SECONDS = 3.0
CHECK_MARGIN_SECONDS = 0.3
FRESH_SECONDS = 1.0  # a check answers from a reading at most this old
POLL_SECONDS = 2.0
AFTER_COMMAND_SECONDS = 0.3  # Home Assistant takes a moment to report the new state
COMMAND_EXPIRY_SECONDS = 5.0  # a turn that waited longer than this behind a slow server is dropped
IMAGE_RETRIES = 3
LOG_REPEAT_SECONDS = 60.0
DRAW_SECONDS = 10.0

ENTITY = re.compile(r"^[a-z0-9_]+\.[a-z0-9_]+$")
SERVICE = ENTITY

# What a press does, by domain. Anything else is toggled with homeassistant.toggle.
RUN = {"scene": "turn_on", "script": "turn_on", "button": "press", "input_button": "press"}
PRESS = {"cover": "toggle", "media_player": "media_play_pause"}
READ_ONLY = {"sensor", "binary_sensor", "weather", "sun", "person", "device_tracker", "zone", "calendar", "event",
             "update", "image", "camera", "air_quality", "number", "input_number", "input_text", "input_datetime"}

ON_STATES = {"on", "open", "opening", "playing", "home", "unlocked", "unlocking", "heat", "cool", "heat_cool",
             "auto", "dry", "fan_only", "active"}
OFF_STATES = {"off", "closed", "closing", "paused", "idle", "standby", "not_home", "locked", "locking", "stopped"}
GONE_STATES = {"unavailable", "unknown"}

UP = {"clockwise", "right", "up"}
DOWN = {"counter_clockwise", "left", "down"}


def suggestions_message(request, values):
    """The answer to a lookup with as many of `values` as fit, whole, in one line the app takes (64 KiB, newline
    included, as json.dumps writes it): a longer line would close the connection and restart the plugin."""
    message = {"type": "result", "request": request, "ok": True, "values": []}
    used = len(json.dumps(message)) + 1  # the newline
    for value in values[:MAX_SUGGESTIONS]:
        size = len(json.dumps(value)) + (2 if message["values"] else 0)  # ", " between entries
        if used + size > MAX_LINE:
            break
        message["values"].append(value)
        used += size
    return message


class HomeAssistantError(Exception):
    pass


def base_url(params):
    """The server's address from the parameters: http or https, a host, no user, query or fragment."""
    text = str((params or {}).get("url") or "").strip()
    parts = urllib.parse.urlsplit(text)
    if parts.scheme not in ("http", "https") or not parts.hostname:
        raise HomeAssistantError("the Home Assistant address must start with http:// or https://, such as "
                                 "http://homeassistant.local:8123")
    if parts.username or parts.password or parts.query or parts.fragment:
        raise HomeAssistantError("the Home Assistant address must be only a scheme, host, port and path")
    try:
        parts.port  # a port that is not a number raises
    except ValueError:
        raise HomeAssistantError("the Home Assistant address has a port that is not a number")
    return urllib.parse.urlunsplit((parts.scheme, parts.netloc, parts.path.rstrip("/"), "", ""))


def entity_of(params, name="entity", required=True):
    value = str((params or {}).get(name) or "").strip()
    if not value and not required:
        return None
    if not ENTITY.match(value):
        raise HomeAssistantError("%r is not an entity id such as light.desk" % value[:80])
    return value


def step_of(params):
    value = (params or {}).get("step", 10)
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        value = 10
    return min(50, max(1, value))


def number(value):
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        return None
    return value


class NoRedirects(urllib.request.HTTPRedirectHandler):
    """Home Assistant's API does not redirect; following one could send the token elsewhere."""

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        raise HomeAssistantError("Home Assistant answered with a redirect, which is not followed (is the address "
                                 "right, and does it use https if the server asks for it?)")


OPENER = urllib.request.build_opener(NoRedirects)


class Server:
    """Talks to Home Assistant's REST API. `open` is OPENER.open, replaced in tests."""

    def __init__(self, open=None):
        self.open = open or OPENER.open

    def request(self, base, token, method, path, body=None, timeout=REQUEST_SECONDS, answer=True,
                limit=MAX_RESPONSE):
        if not token:
            raise HomeAssistantError("no access token: set one in Settings > Plugins")
        data = None if body is None else json.dumps(body).encode("utf-8")
        request = urllib.request.Request(base + path, data=data, method=method)
        request.add_header("Authorization", "Bearer " + token)
        request.add_header("Content-Type", "application/json")
        host = urllib.parse.urlsplit(base).netloc
        try:
            with self.open(request, timeout=max(0.1, timeout)) as response:
                raw = response.read(limit + 1)
        except urllib.error.HTTPError as error:
            raise HomeAssistantError(explain_status(error.code, path, read_error(error)))
        except urllib.error.URLError as error:
            raise HomeAssistantError("could not reach %s: %s" % (host, error.reason))
        except (socket.timeout, TimeoutError):
            raise HomeAssistantError("%s did not answer in time" % host)
        except OSError as error:
            raise HomeAssistantError("could not reach %s: %s" % (host, error))
        if not answer:
            return None  # a service call's answer (the states it changed) is not needed, however large
        if len(raw) > limit:
            raise HomeAssistantError("Home Assistant's answer was larger than %d bytes" % limit)
        try:
            return json.loads(raw.decode("utf-8")) if raw else None
        except ValueError:
            raise HomeAssistantError("Home Assistant's answer was not JSON (is the address right?)")

    def state(self, base, token, entity, timeout=REQUEST_SECONDS):
        state = self.request(base, token, "GET", "/api/states/" + entity, timeout=timeout)
        if not isinstance(state, dict) or not isinstance(state.get("state"), str):
            raise HomeAssistantError("Home Assistant sent no state for %s" % entity)
        if not isinstance(state.get("attributes"), dict):
            state["attributes"] = {}
        return state

    def suggestions(self, base, token, param):
        """(value, label) for every entity (param "entity") or service (param "service"), sorted by value."""
        if param == "entity":
            states = self.request(base, token, "GET", "/api/states", limit=MAX_LIST_RESPONSE)
            found = {}
            for state in states if isinstance(states, list) else []:
                entity = state.get("entity_id") if isinstance(state, dict) else None
                if isinstance(entity, str) and ENTITY.match(entity):
                    found[entity] = friendly(entity, state)
        elif param == "service":
            domains = self.request(base, token, "GET", "/api/services", limit=MAX_LIST_RESPONSE)
            found = {}
            for domain in domains if isinstance(domains, list) else []:
                services = domain.get("services") if isinstance(domain, dict) else None
                for name in services if isinstance(services, dict) else []:
                    service = "%s.%s" % (domain.get("domain"), name)
                    if SERVICE.match(service):
                        found[service] = service
        else:
            raise HomeAssistantError("no suggestions for %s" % param)
        return sorted(found.items())

    def call(self, base, token, service, data, timeout=REQUEST_SECONDS):
        domain, name = service.split(".", 1)
        self.request(base, token, "POST", "/api/services/%s/%s" % (domain, name), data, timeout=timeout,
                     answer=False)


def read_error(error):
    try:
        text = error.read(4096).decode("utf-8", "replace")
    except Exception:
        return ""
    try:
        message = json.loads(text).get("message")
        if isinstance(message, str):
            return message
    except (ValueError, AttributeError):
        pass
    return " ".join(text.split())


def explain_status(code, path, detail):
    if code == 401:
        return "Home Assistant refused the access token (401): make a new long-lived access token in your " \
               "Home Assistant profile and set it in Settings > Plugins"
    if code == 404 and path.startswith("/api/states/"):
        return "Home Assistant has no entity %s" % path[len("/api/states/"):]
    if code == 404:
        return "Home Assistant does not know that service (404)"
    if code == 400:
        return "Home Assistant refused the request (400)%s" % (": " + detail[:200] if detail else "")
    return "Home Assistant answered %d%s" % (code, ": " + detail[:200] if detail else "")


def domain_of(entity):
    return entity.split(".", 1)[0]


def press_service(entity, state):
    """What a press does: (service, data), or None for an entity that only shows its state. `state` is the entity's
    state when it is needed (a lock), else may be None."""
    domain = domain_of(entity)
    data = {"entity_id": entity}
    if domain in RUN:
        return "%s.%s" % (domain, RUN[domain]), data
    if domain in PRESS:
        return "%s.%s" % (domain, PRESS[domain]), data
    if domain == "lock":
        current = (state or {}).get("state")
        return ("lock.unlock" if current in ("locked", "locking", "jammed") else "lock.lock"), data
    if domain == "counter":
        return "counter.increment", data
    if domain in READ_ONLY:
        return None
    return "homeassistant.toggle", data


def needs_state(entity, turn):
    """Whether a press (turn False) or a turn (+1 or -1) needs the entity's state first."""
    domain = domain_of(entity)
    if turn:
        return domain in ("media_player", "cover", "climate")
    return domain == "lock"


def clamp(value, low, high):
    return min(high, max(low, value))


def turn_service(entity, direction, step, state):
    """What a turn of `direction` steps (positive up) does: (service, data), or None when turning does nothing."""
    domain = domain_of(entity)
    data = {"entity_id": entity}
    attributes = (state or {}).get("attributes") or {}
    if domain == "light":
        data["brightness_step_pct"] = clamp(direction * step, -100, 100)
        return "light.turn_on", data
    if domain == "media_player":
        volume = number(attributes.get("volume_level"))
        if volume is None:
            return ("media_player.volume_up" if direction > 0 else "media_player.volume_down"), data
        data["volume_level"] = round(clamp(volume + direction * step / 100.0, 0.0, 1.0), 2)
        return "media_player.volume_set", data
    if domain == "cover":
        position = number(attributes.get("current_position"))
        if position is None:
            return ("cover.open_cover" if direction > 0 else "cover.close_cover"), data
        data["position"] = int(clamp(position + direction * step, 0, 100))
        return "cover.set_cover_position", data
    if domain == "fan":
        data["percentage_step"] = clamp(step, 1, 100)
        return ("fan.increase_speed" if direction > 0 else "fan.decrease_speed"), data
    if domain in ("input_number", "counter"):  # the entity's own step; turns merged into one are one step
        return ("%s.increment" if direction > 0 else "%s.decrement") % domain, data
    if domain == "climate":
        target = number(attributes.get("temperature"))
        if target is None:
            return None
        unit = number(attributes.get("target_temp_step")) or 0.5
        low = number(attributes.get("min_temp"))
        high = number(attributes.get("max_temp"))
        target += direction * unit
        if low is not None:
            target = max(low, target)
        if high is not None:
            target = min(high, target)
        data["temperature"] = round(target, 1)
        return "climate.set_temperature", data
    return None


def level_needs_state(entity):
    return domain_of(entity) in ("input_number", "climate")


def level_service(entity, percent, state):
    """What a fader at `percent` (0 to 100) does: (service, data), or None when a fader does nothing for it."""
    domain = domain_of(entity)
    data = {"entity_id": entity}
    attributes = (state or {}).get("attributes") or {}
    if domain == "light":
        if percent <= 0:
            return "light.turn_off", data
        data["brightness_pct"] = percent
        return "light.turn_on", data
    if domain == "media_player":
        data["volume_level"] = round(percent / 100.0, 2)
        return "media_player.volume_set", data
    if domain == "cover":
        data["position"] = percent
        return "cover.set_cover_position", data
    if domain == "fan":
        data["percentage"] = percent
        return "fan.set_percentage", data
    if domain in ("input_number", "climate"):
        low_name, high_name = ("min", "max") if domain == "input_number" else ("min_temp", "max_temp")
        low, high = number(attributes.get(low_name)), number(attributes.get(high_name))
        if low is None or high is None or high < low:
            return None
        step = number(attributes.get("step" if domain == "input_number" else "target_temp_step")) or \
            (1 if domain == "input_number" else 0.5)
        value = low + (high - low) * percent / 100.0
        value = clamp(low + round((value - low) / step) * step, low, high)
        if domain == "input_number":
            data["value"] = round(value, 6)
            return "input_number.set_value", data
        data["temperature"] = round(value, 1)
        return "climate.set_temperature", data
    return None


def percent_of(input):
    """A fader's position in the input, as a whole percent, or None."""
    position = input.get("position") if isinstance(input.get("position"), dict) else {}
    raw, maximum = number(position.get("raw")), number(position.get("maximum"))
    if input.get("gesture") != "position_changed" or raw is None or not maximum or maximum <= 0:
        return None
    return int(clamp(round(raw * 100.0 / maximum), 0, 100))


def is_on(state):
    return state.get("state") in ON_STATES


# What a key shows: `kind` is on, off, value, run, gone (unavailable), connect (no token yet) or error.
Face = collections.namedtuple("Face", "kind name main detail colour")


def friendly(entity, state):
    name = (state or {}).get("attributes", {}).get("friendly_name")
    return name if isinstance(name, str) and name.strip() else entity


def hex_colour(rgb):
    if isinstance(rgb, (list, tuple)) and len(rgb) == 3 and all(number(part) is not None for part in rgb):
        return "%02x%02x%02x" % tuple(int(clamp(part, 0, 255)) for part in rgb)
    return ""


def face_of(entity, state):
    """The face for an entity's state."""
    name = friendly(entity, state)
    value = state.get("state", "")
    attributes = state.get("attributes") or {}
    domain = domain_of(entity)
    if value in GONE_STATES:
        return Face("gone", name, "", value, "")
    if domain in RUN:
        return Face("run", name, "", "", "")
    if value in ON_STATES or value in OFF_STATES:
        on = value in ON_STATES
        detail, colour = "", ""
        if domain == "light" and on:
            brightness = number(attributes.get("brightness"))
            if brightness is not None:
                detail = "%d%%" % round(clamp(brightness, 0, 255) * 100 / 255.0)
            colour = hex_colour(attributes.get("rgb_color"))
        elif domain == "media_player":
            title = attributes.get("media_title")
            detail = title if isinstance(title, str) and on else value
        elif domain == "cover":
            position = number(attributes.get("current_position"))
            detail = "%d%%" % position if position is not None else value
        elif domain == "climate":
            current = number(attributes.get("current_temperature"))
            target = number(attributes.get("temperature"))
            detail = " → ".join("%g°" % part for part in (current, target) if part is not None)
        elif domain == "fan" and on:
            percentage = number(attributes.get("percentage"))
            detail = "%d%%" % percentage if percentage is not None else ""
        else:
            detail = value.replace("_", " ")
        return Face("on" if on else "off", name, "", detail[:40], colour)
    unit = attributes.get("unit_of_measurement")
    main = value if not isinstance(unit, str) or not unit else "%s %s" % (value, unit)
    return Face("value", name, main[:24], "", "")


class Artist:
    """Draws faces with render.js, keeping the last few."""

    def __init__(self, folder, run=subprocess.run):
        self.folder = folder
        self.run = run
        self.cache = collections.OrderedDict()

    def image(self, face, dial=False):
        """(signature, base64 image) for the face: a 72x72 PNG on a key, 240x240 on the dial."""
        signature = tuple(face) + (("dial",) if dial else ())
        if signature in self.cache:
            self.cache.move_to_end(signature)
            return signature, self.cache[signature]
        out = os.path.join(self.folder, "dial.png" if dial else "key.png")
        done = self.run(
            [OSASCRIPT, "-l", "JavaScript", os.path.join(HERE, "render.js"), out, "dial" if dial else "key",
             face.kind, face.name, face.main, face.detail, face.colour],
            capture_output=True,
            text=True,
            timeout=DRAW_SECONDS,
        )
        if done.returncode != 0:
            raise HomeAssistantError("drawing the key failed: " + " ".join(done.stderr.split())[-300:])
        with open(out, "rb") as file:
            data = file.read()
        limit = MAX_DIAL_IMAGE if dial else MAX_IMAGE
        if len(data) > limit:
            raise HomeAssistantError("the key image is %d bytes, more than %d" % (len(data), limit))
        image = base64.b64encode(data).decode("ascii")
        self.cache[signature] = image
        while len(self.cache) > 32:
            self.cache.popitem(last=False)
        return signature, image


def direction_of(gesture):
    if gesture in UP:
        return 1
    if gesture in DOWN:
        return -1
    return 0


class Plugin:
    """The plugin's state: tokens learned, keys on screen, the images sent to them, and queued work."""

    def __init__(self, send, server, artist, start_threads=True, clock=time.monotonic):
        self.send = send
        self.server = server
        self.artist = artist
        self.clock = clock
        self.lock = threading.RLock()
        self.poll_ready = threading.Condition(self.lock)
        self.work_ready = threading.Condition(self.lock)
        self.next_id = 1
        self.connection = None  # (base url, token), learned from invokes and checks, in memory only
        self.told_secrets = False  # the app sent a secrets message: it sends them at start, so no press is needed
        # key id -> {"entity", "module", "shown", "retries"}
        self.keys = {}
        self.waiting = {}  # set_image id -> (key id, signature)
        self.wake = False
        self.logged = {}
        self.work = collections.deque()  # dicts: {"queued", "kind": press|turn|service, ..., "request"}
        self.latest = {}  # (base, entity) -> (time, state)
        if start_threads:
            for target in (self.poll_loop, self.work_loop):
                threading.Thread(target=target, daemon=True).start()

    # --- Sending ---

    def log(self, message, once=False):
        moment = self.clock()
        with self.lock:
            if once:
                last = self.logged.get(message)
                if last is not None and moment - last < LOG_REPEAT_SECONDS:
                    return
                self.logged[message] = moment
                if len(self.logged) > 64:
                    self.logged.pop(next(iter(self.logged)))
        self.send({"type": "log", "message": message[:1000]})

    def request(self, message, signature=None):
        with self.lock:
            message["id"] = self.next_id
            self.next_id += 1
            if message["type"] == "set_image":
                self.waiting[message["id"]] = (message["key"], signature)
        self.send(message)

    def result(self, request, error=None, value=None):
        if request is None:
            return
        message = {"type": "result", "request": request, "ok": error is None}
        if error is not None:
            message["error"] = str(error)[:500]
        elif value is not None:
            message["value"] = value
        self.send(message)

    # --- Tokens ---

    def learn(self, base, params):
        """Keeps the server and token an invoke or check carries, for the keys on screen and input events."""
        token = (params or {}).get("token")
        if not isinstance(token, str) or not token:
            return self.token_for(base)
        with self.lock:
            changed = self.connection != (base, token)
            if changed:
                self.connection = (base, token)
                self.latest.clear()
                for entry in self.keys.values():
                    entry["shown"] = None
        if changed:
            self.refresh()
        return token

    def secrets(self, message):
        """The address and token the app sends when the plugin starts and when either changes (the manifest's
        secrets_at_start permission), so keys show the state before any press. One that is missing or not a valid
        address forgets the server: the keys then ask for it to be set up in Settings > Plugins."""
        values = message.get("values")
        values = values if isinstance(values, dict) else {}
        with self.lock:
            self.told_secrets = True
        try:
            base = base_url(values)
        except HomeAssistantError as error:
            base = None
            if values.get("url"):
                self.log("The address in Settings > Plugins is not usable: %s" % error)
        if base and isinstance(values.get("token"), str) and values["token"]:
            self.learn(base, values)
            return
        with self.lock:
            changed = self.connection is not None
            self.connection = None
            self.latest.clear()
            for entry in self.keys.values():
                entry["shown"] = None
        self.refresh()
        if changed:
            self.log("Set the address and the access token in Settings > Plugins.")

    def token_for(self, base):
        """The token, only for the server it came with."""
        with self.lock:
            return self.connection[1] if self.connection and self.connection[0] == base else None

    def known_base(self):
        with self.lock:
            return self.connection[0] if self.connection else None

    # --- Messages from the app ---

    def handle(self, message):
        kind = message.get("type")
        if kind == "ping":
            self.send({"type": "pong"})
        elif kind == "invoke":
            self.invoke(message)
        elif kind == "event":
            if message.get("action") == "entity":
                self.event(message)
        elif kind == "check":
            threading.Thread(target=self.check, args=(message,), daemon=True).start()
        elif kind == "lookup":
            threading.Thread(target=self.lookup, args=(message,), daemon=True).start()
        elif kind == "appear":
            self.appear(message)
        elif kind == "disappear":
            with self.lock:
                self.keys.pop(message.get("key"), None)
        elif kind == "reply":
            self.reply(message)
        elif kind == "secrets":
            self.secrets(message)

    def appear(self, message):
        key = message.get("key")
        if message.get("action") != "entity" or not key:
            return
        params = message.get("params")
        control = message.get("control") if isinstance(message.get("control"), dict) else {}
        try:
            entry = {"entity": entity_of(params), "module": control.get("module"), "shown": None, "retries": 0}
        except HomeAssistantError as error:
            self.log("a key cannot be drawn: %s" % error, once=True)
            return
        with self.lock:
            self.keys[key] = entry
        self.refresh()

    def reply(self, message):
        refused = not message.get("ok")
        with self.lock:
            key, signature = self.waiting.pop(message.get("id"), (None, None))
            entry = self.keys.get(key)
            if entry is not None and entry["shown"] == signature:
                if not refused:
                    entry["retries"] = 0
                elif entry["retries"] < IMAGE_RETRIES:
                    entry["retries"] += 1
                    entry["shown"] = None
        if refused:
            self.log("a key image was refused: %s" % message.get("error", ""), once=True)

    def invoke(self, message):
        request = message.get("request")
        action = message.get("action")
        params = message.get("params") or {}
        try:
            base = base_url(params)
            self.learn(base, params)
            if action == "entity":
                entity = entity_of(params)
                input = message.get("input") if isinstance(message.get("input"), dict) else {}
                direction = direction_of(input.get("gesture"))
                percent = percent_of(input)
                if percent is not None:
                    self.queue({"kind": "level", "base": base, "entity": entity, "percent": percent,
                                "request": request})
                elif direction:
                    self.queue({"kind": "turn", "base": base, "entity": entity, "direction": direction,
                                "step": step_of(params), "request": request})
                else:
                    self.queue({"kind": "press", "base": base, "entity": entity, "request": request})
            elif action == "service":
                service = str(params.get("service") or "").strip()
                if not SERVICE.match(service):
                    raise HomeAssistantError("%r is not a service such as light.turn_on" % service[:80])
                data = {}
                text = params.get("data")
                if isinstance(text, str) and text.strip():
                    try:
                        data = json.loads(text)
                    except ValueError as error:
                        raise HomeAssistantError("the data is not JSON: %s" % error)
                    if not isinstance(data, dict):
                        raise HomeAssistantError("the data must be a JSON object, such as {\"brightness_pct\": 40}")
                entity = entity_of(params, required=False)
                if entity:
                    data["entity_id"] = entity
                self.queue({"kind": "service", "base": base, "service": service, "data": data,
                            "request": request})
            else:
                raise HomeAssistantError("unknown action %s" % action)
        except HomeAssistantError as error:
            self.result(request, error)

    def event(self, message):
        """Input on a control bound to "entity" that is not its own binding: a knob's press, a key's release."""
        params = message.get("params") or {}
        gesture = message.get("gesture")
        control = message.get("control") if isinstance(message.get("control"), dict) else {}
        direction = direction_of(gesture)
        if direction:
            kind = "turn"
        elif gesture == "short_press" or (gesture == "pressed" and control.get("module") == KNOB_MODULE):
            # A knob's press, or the dial's click (it reports the raw pressed and released of a click and then
            # short_press: act once, on that). A key's press is never an event that acts: a key bound by its Release
            # would otherwise toggle twice, at the press and at the release.
            kind = "press"
        else:
            return  # a release, a long press
        try:
            entity = entity_of(params)
        except HomeAssistantError as error:
            self.log("ignored input: %s" % error, once=True)
            return
        base = self.known_base()
        if base is None:
            if self.told_secrets:
                self.log("set the address and the access token in Settings > Plugins; until then turning and "
                         "input events do nothing", once=True)
            else:
                self.log("press a key bound to Home Assistant once so the plugin gets the access token; until then "
                         "turning and input events do nothing", once=True)
            return
        item = {"kind": kind, "base": base, "entity": entity, "request": None}
        if direction:
            item.update(direction=direction, step=step_of(params))
        self.queue(item)

    def lookup(self, message):
        """The editor's suggestions for an entity or a service, from the server in Settings > Plugins. Just after
        the start the app's secrets may still be on their way, so it waits for them a moment."""
        request = message.get("request")
        try:
            deadline = time.monotonic() + LOOKUP_WAIT_SECONDS
            while not self.told_secrets and time.monotonic() < deadline:
                time.sleep(0.05)
            base = self.known_base()
            token = self.token_for(base) if base else None
            if not base or not token:
                raise HomeAssistantError("set the address and the access token in Settings > Plugins first")
            found = self.server.suggestions(base, token, message.get("param"))
            self.send(suggestions_message(request, [{"value": value, "label": label} for value, label in found]))
        except Exception as error:
            self.result(request, error)

    def check(self, message):
        request = message.get("request")
        try:
            condition = message.get("condition")
            if condition not in ("is_on", "state_is"):
                raise HomeAssistantError("unknown condition %s" % condition)
            params = message.get("params") or {}
            base, entity = base_url(params), entity_of(params)
            token = self.learn(base, params)
            budget = CHECK_SECONDS
            timeout_ms = number(message.get("timeout_ms"))
            if timeout_ms is not None:
                budget = min(budget, timeout_ms / 1000.0)
            with self.lock:
                fresh = self.latest.get((base, entity))
            if fresh and self.clock() - fresh[0] < FRESH_SECONDS:
                state = fresh[1]
            else:
                state = self.server.state(base, token, entity, timeout=budget - CHECK_MARGIN_SECONDS)
                self.remember(base, entity, state)
            if condition == "is_on":
                value = is_on(state)
            else:
                value = state.get("state") == str(params.get("state") or "").strip()
            self.result(request, value=value)
        except Exception as error:  # A failed check fails the press, and neither branch runs.
            self.result(request, error)

    def remember(self, base, entity, state):
        with self.lock:
            self.latest[(base, entity)] = (self.clock(), state)

    # --- Work, one item at a time, in order ---

    def queue(self, item):
        item["queued"] = self.clock()
        with self.lock:
            self.work.append(item)
            self.work_ready.notify()

    def next_work(self, block=True):
        """The oldest item, with the turns right behind it on the same entity merged into it. Turns that waited too
        long are dropped; presses and services are answered, so they always run."""
        dropped = 0
        with self.lock:
            while True:
                while not self.work:
                    if not block:
                        return None
                    self.work_ready.wait()
                item = self.work.popleft()
                if item["kind"] == "turn" and item["request"] is None and \
                        self.clock() - item["queued"] > COMMAND_EXPIRY_SECONDS:
                    dropped += 1
                    continue
                break
            # A fader moved again before Home Assistant was told: only where it is now matters.
            while item["kind"] == "level" and self.work and self.work[0]["kind"] == "level" and \
                    (self.work[0]["base"], self.work[0]["entity"]) == (item["base"], item["entity"]):
                self.result(item["request"])
                item = self.work.popleft()
            if item["kind"] == "turn":
                while self.work:
                    following = self.work[0]
                    if following["kind"] != "turn" or (following["base"], following["entity"]) != \
                            (item["base"], item["entity"]) or following["request"] is not None:
                        break
                    self.work.popleft()
                    item["direction"] += following["direction"]
        if dropped:
            self.log("dropped %d turn(s) that waited too long for Home Assistant" % dropped)
        return item

    def run_item(self, item):
        request = item.get("request")
        error = None
        try:
            note = self.perform(item)
            if note:
                self.log(note, once=True)
        except Exception as failure:
            error = failure
            if request is None:  # an input event has no result to carry it
                self.log("%s failed: %s" % (item["kind"], failure), once=True)
        with self.lock:
            if item["kind"] == "service":
                # Any service can change any entity: forget every reading of that server before answering, so a
                # check right after it reads Home Assistant again.
                for cached in [cached for cached in self.latest if cached[0] == item["base"]]:
                    del self.latest[cached]
            else:
                self.latest.pop((item["base"], item["entity"]), None)
        self.result(request, error)
        if item["kind"] != "service":
            time.sleep(AFTER_COMMAND_SECONDS)
        self.refresh()

    def perform(self, item):
        base = item["base"]
        token = self.token_for(base)
        if item["kind"] == "service":
            self.server.call(base, token, item["service"], item["data"])
            return None
        entity = item["entity"]
        turn = item.get("direction", 0) if item["kind"] == "turn" else 0
        if item["kind"] == "turn" and turn == 0:
            return None  # turns that cancel out
        if item["kind"] == "level":
            state = self.server.state(base, token, entity) if level_needs_state(entity) else None
            planned = level_service(entity, item["percent"], state)
            if planned is None:
                raise HomeAssistantError("a fader cannot set %s" % entity)
            self.server.call(base, token, planned[0], planned[1])
            return None
        state = self.server.state(base, token, entity) if needs_state(entity, turn) else None
        if item["kind"] == "turn":
            planned = turn_service(entity, turn, item["step"], state)
            if planned is None:
                return "turning does nothing for %s" % entity
        else:
            planned = press_service(entity, state)
            if planned is None:
                return None  # a sensor: a press only redraws it
        self.server.call(base, token, planned[0], planned[1])
        return None

    def work_loop(self):
        while True:
            self.run_item(self.next_work())

    # --- Key images ---

    def refresh(self):
        with self.lock:
            self.wake = True
            self.poll_ready.notify()

    def faces(self):
        """The face of every (base, entity) with a key on screen, reading Home Assistant for each."""
        with self.lock:
            wanted = sorted({entry["entity"] for entry in self.keys.values()})
            base, token = self.connection or (None, None)
        faces = {}
        for entity in wanted:
            if token is None:
                faces[entity] = Face("connect", entity, "", "set up" if self.told_secrets else "press once", "")
                continue
            try:
                state = self.server.state(base, token, entity)
            except HomeAssistantError as error:
                self.log("could not read %s: %s" % (entity, error), once=True)
                text = str(error)
                short = "token refused" if "401" in text else "no such entity" if "has no entity" in text \
                    else "offline"
                faces[entity] = Face("error", entity, "", short, "")
                continue
            self.remember(base, entity, state)
            faces[entity] = face_of(entity, state)
        return faces

    def poll_once(self):
        faces = self.faces()
        pictures = {}
        with self.lock:
            wanted = {(entry["entity"], entry["module"] == DIAL_MODULE) for entry in self.keys.values()}
        for entity, dial in sorted(wanted):
            face = faces.get(entity)
            if face is None:
                continue
            try:
                pictures[(entity, dial)] = self.artist.image(face, dial=dial)
            except Exception as error:
                self.log("could not draw %s: %s" % (entity, error), once=True)
        with self.lock:
            due = []
            for key, entry in self.keys.items():
                picture = pictures.get((entry["entity"], entry["module"] == DIAL_MODULE))
                if picture is None or entry["shown"] == picture[0]:
                    continue
                if entry["shown"] is not None:
                    entry["retries"] = 0
                entry["shown"] = picture[0]
                due.append((key, picture))
        for key, (signature, image) in due:
            self.request({"type": "set_image", "key": key, "image": image}, signature)

    def poll_loop(self):
        while True:
            with self.lock:
                if not self.wake:
                    self.poll_ready.wait(POLL_SECONDS if self.keys else None)
                self.wake = False
            self.poll_once()


def main():
    connection = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    connection.connect(os.environ["OSH_PLUGIN_SOCKET"])
    lines = connection.makefile("r", encoding="utf-8")
    sending = threading.Lock()

    def send(message):
        with sending:
            connection.sendall((json.dumps(message) + "\n").encode("utf-8"))

    send({"type": "hello", "id": os.environ["OSH_PLUGIN_ID"], "token": os.environ["OSH_PLUGIN_TOKEN"]})
    welcome = json.loads(lines.readline() or "null")
    if not welcome or welcome.get("type") != "welcome":
        print("the app refused the connection:", welcome, file=sys.stderr)
        return 1

    data = os.environ.get("OSH_PLUGIN_DATA")
    if data and os.path.isdir(data):
        folder = os.path.join(data, "keys")
        os.makedirs(folder, mode=0o700, exist_ok=True)
    else:
        folder = tempfile.mkdtemp(prefix="homeassistant-")
        atexit.register(shutil.rmtree, folder, True)
        signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))  # the app stops plugins with SIGTERM
    plugin = Plugin(send, Server(), Artist(folder))
    for line in lines:
        try:
            message = json.loads(line)
        except ValueError:
            continue
        if isinstance(message, dict):
            try:
                plugin.handle(message)
            except Exception as error:  # one odd message must not stop the plugin
                plugin.log("could not handle a %s message: %s" % (message.get("type"), error), once=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
