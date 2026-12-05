"""Meeting Mute: an OpenStreamHub plugin that mutes your microphone and turns your camera on or off in meetings, using
only the Python standard library.

Action "mic": mutes or unmutes, or talks while the key is held (push to talk). Its key shows whether you are muted.
- Zoom: clicks Mute audio / Unmute audio in Zoom's meeting menu, found by its shortcut (Command-Shift-A) so any
  language works. The item's English name also tells whether you are muted; in another language only toggling works.
- The Mac's microphone: sets the input volume to 0 and back, which silences the microphone for every app (Google
  Meet, Teams, Discord, a browser), though the app's own mute button does not change.
- Microsoft Teams: sends Teams its Command-Shift-M shortcut, bringing Teams to the front for a moment. Teams says
  nothing about whether you are muted (its local control API was retired in June 2026), so only toggling works.
- Auto: Zoom while it is in a meeting, otherwise the Mac's microphone.

Action "camera": Zoom's Start video / Stop video, or Teams' Command-Shift-O.

Conditions "muted" and "in_meeting".

Zoom's menu and Teams' shortcut use System Events, so macOS asks for the Accessibility permission for OpenStreamHub.
The input volume needs no permission. Keys are drawn by render.js with AppKit, through osascript.

Fields it does not know, in any message, are ignored: newer apps may add some.
"""

import atexit
import base64
import collections
import json
import os
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))
OSASCRIPT = "/usr/bin/osascript"
PGREP = "/usr/bin/pgrep"
SCRIPT = os.path.join(HERE, "meeting.applescript")
ZOOM_PROCESS = "zoom.us"
TEAMS_PROCESS = "MSTeams"
MAX_IMAGE = 32 * 1024
MAX_DIAL_IMAGE = 40 * 1024
DIAL_MODULE = "m131e"
SCRIPT_SECONDS = 5.0
CHECK_SECONDS = 3.0
CHECK_MARGIN_SECONDS = 0.3
POLL_SECONDS = 1.0
AFTER_COMMAND_SECONDS = 0.2
DEFAULT_LEVEL = 75  # the input volume an unmute sets when no earlier level is known
IMAGE_RETRIES = 3
LOG_REPEAT_SECONDS = 60.0
DRAW_SECONDS = 10.0

MIC_APPS = ("auto", "zoom", "system", "teams")
CAMERA_APPS = ("zoom", "teams")
MODES = ("toggle", "push_to_talk", "mute", "unmute")
LABELS = {"zoom": "Zoom", "system": "Mac mic", "teams": "Teams"}

# What an app says: `meeting` False when there is nothing to mute (Zoom not running or not in a meeting); `muted`
# and `camera` None when not known.
Status = collections.namedtuple("Status", "app meeting muted camera")


class MeetingError(Exception):
    pass


def choice(params, name, allowed, default):
    value = (params or {}).get(name, default)
    return value if value in allowed else default


def explain(stderr):
    text = " ".join((stderr or "").split())
    if "-1719" in text or "-25211" in text or "assistive access" in text:
        return "macOS does not allow OpenStreamHub to use the menus of other apps: allow it in System Settings > " \
               "Privacy & Security > Accessibility"
    if "-1743" in text:
        return "macOS does not allow OpenStreamHub to control System Events: allow it in System Settings > " \
               "Privacy & Security > Automation"
    if "-1728" in text and "teams2" in text:
        return "Microsoft Teams is not installed"
    return text[-300:] or "the script failed"



class ZoomMenu:
    """Zoom's meeting menu as meeting.applescript lists it. Its audio and video items are found by their shortcuts
    (Command-Shift-A and Command-Shift-V), so any language works for a toggle; by their English names when the
    shortcuts were changed. Whether you are muted, or the camera is on, is read from the English names only."""

    SHORTCUTS = {"audio": "a", "video": "v"}
    NAMES = {"audio": {"mute audio": False, "unmute audio": True}, "video": {"start video": False, "stop video": True}}

    def __init__(self, index, items):
        self.index = index
        self.items = items  # (index, key, modifiers, name)

    @classmethod
    def parse(cls, text):
        lines = text.splitlines()
        head = lines[0].split("\t") if lines else []
        if len(head) != 2 or head[0] != "menu" or not head[1].isdigit():
            raise MeetingError("Zoom's menu could not be read")
        items = []
        for line in lines[1:]:
            parts = line.split("\t", 3)
            if len(parts) == 4 and parts[0].isdigit():
                items.append((int(parts[0]), parts[1].strip().lower(), parts[2].strip(), parts[3].strip()))
        return cls(int(head[1]), items)

    def item(self, kind):
        for item in self.items:
            if item[1] == self.SHORTCUTS[kind] and item[2] == "1":  # 1: Command and Shift
                return item
        for item in self.items:
            if item[3].lower() in self.NAMES[kind]:
                return item
        return None

    def state(self, kind):
        item = self.item(kind)
        return None if item is None else self.NAMES[kind].get(item[3].lower())


class Mac:
    """Reads and drives Zoom, Teams and the input volume. `run` is subprocess.run, replaced in tests."""

    def __init__(self, folder, run=subprocess.run):
        self.folder = folder
        self.run = run
        self.zoom_index = None  # where Zoom's meeting menu was last found

    def running(self, process):
        try:
            done = self.run([PGREP, "-x", process], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                            timeout=SCRIPT_SECONDS)
        except subprocess.TimeoutExpired:
            raise MeetingError("pgrep did not answer in time")
        return done.returncode == 0

    def script(self, *args, timeout=SCRIPT_SECONDS):
        try:
            done = self.run([OSASCRIPT, SCRIPT] + list(args), capture_output=True, text=True,
                            timeout=max(0.1, timeout))
        except subprocess.TimeoutExpired:
            raise MeetingError("macOS did not answer in time")
        if done.returncode != 0:
            raise MeetingError(explain(done.stderr))
        return done.stdout.strip()

    # --- Zoom ---

    def zoom_menu(self, timeout=SCRIPT_SECONDS):
        """Zoom's meeting menu, or None when Zoom is not in a meeting. It is found by its shortcuts, so Zoom may be in
        any language; the index of the menu found is passed back next time, which skips the search."""
        if not self.running(ZOOM_PROCESS):
            return None
        args = ["zoom-menu"] + ([str(self.zoom_index)] if self.zoom_index else [])
        text = self.script(*args, timeout=timeout)
        if text == "no_meeting":
            return None
        return ZoomMenu.parse(text)

    def zoom(self, timeout=SCRIPT_SECONDS):
        menu = self.zoom_menu(timeout)
        if menu is None:
            return Status("zoom", False, None, None)
        self.zoom_index = menu.index
        return Status("zoom", True, menu.state("audio"), menu.state("video"))

    def zoom_click(self, kind, wanted=None):
        """Clicks Zoom's audio or video item: always, or, with `wanted` (True: muted or camera on), only when it is not
        already so. False when the menu has no such item."""
        menu = self.zoom_menu()
        if menu is None:
            raise MeetingError("Zoom is not in a meeting")
        self.zoom_index = menu.index
        item = menu.item(kind)
        if item is None:
            return False
        if wanted is not None:
            state = menu.state(kind)
            if state is None:
                raise MeetingError("Zoom's menu is not in English, so the plugin cannot tell whether %s; use On press: "
                                   "Toggle" % ("you are muted" if kind == "audio" else "the camera is on"))
            if state == wanted:
                return True  # already as wanted: nothing to click
        self.script("zoom-click", str(menu.index), str(item[0]))
        return True

    # --- The Mac's microphone ---

    def level_file(self):
        return os.path.join(self.folder, "input-level")

    def saved_level(self):
        try:
            with open(self.level_file()) as file:
                level = int(file.read().strip())
            return level if 0 < level <= 100 else DEFAULT_LEVEL
        except (OSError, ValueError):
            return DEFAULT_LEVEL

    def input_level(self, timeout=SCRIPT_SECONDS):
        text = self.script("input-volume", timeout=timeout)
        if text == "none":
            raise MeetingError("this Mac's input device has no volume to set: choose Zoom, or another microphone "
                               "in System Settings > Sound")
        try:
            return int(float(text))
        except ValueError:
            raise MeetingError("macOS gave an input volume that is not a number: %s" % text[:40])

    def system(self, timeout=SCRIPT_SECONDS):
        return Status("system", True, self.input_level(timeout) == 0, None)

    def system_mute(self, mute):
        """Mutes (keeping the level to come back to) or unmutes the Mac's microphone."""
        level = self.input_level()
        if mute:
            if level > 0:
                with open(self.level_file(), "w") as file:
                    file.write(str(level))
                self.script("set-input", "0")
        elif level == 0:
            self.script("set-input", str(self.saved_level()))

    # --- Teams ---

    def teams(self):
        return Status("teams", self.running(TEAMS_PROCESS), None, None)

    def teams_key(self, key):
        if not self.running(TEAMS_PROCESS):
            raise MeetingError("Microsoft Teams is not running")
        self.script("teams-key", key)

    # --- By choice ---

    def status(self, app, timeout=SCRIPT_SECONDS):
        if app == "auto":
            zoom = self.zoom(timeout)
            return zoom if zoom.meeting else self.system(timeout)
        if app == "zoom":
            return self.zoom(timeout)
        if app == "system":
            return self.system(timeout)
        return self.teams()

    def mic_target(self, app, direction=False):
        """The app "auto" stands for now: Zoom while it is in a meeting, else the Mac's microphone. With `direction`
        (a mute or an unmute, not a toggle), Zoom only if it says whether you are muted, which needs it in English."""
        if app == "auto":
            zoom = self.zoom()
            return "zoom" if zoom.meeting and (not direction or zoom.muted is not None) else "system"
        return app

    def set_mic(self, app, mute):
        """mute: True mutes, False unmutes, None toggles."""
        app = self.mic_target(app, mute is not None)
        if app == "teams":
            if mute is not None:
                raise MeetingError("Teams can only toggle: it does not say whether you are muted")
            self.teams_key("m")
            return
        if app == "system":
            if mute is None:
                mute = self.input_level() > 0
            self.system_mute(mute)
            return
        if not self.zoom_click("audio", mute):
            raise MeetingError("Zoom's Meeting menu has no Mute audio item (no audio joined?)")

    def toggle_camera(self, app):
        if app == "teams":
            self.teams_key("o")
            return
        if not self.zoom_click("video"):
            raise MeetingError("Zoom's Meeting menu has no Start video item")


# What a key shows. kind: mic or camera; state: muted, live, on, off, idle (nothing to mute), unknown, error.
Face = collections.namedtuple("Face", "kind app state detail")


def face_of(kind, status):
    app = LABELS.get(status.app, status.app)
    if not status.meeting:
        return Face(kind, app, "idle", "not running" if status.app == "teams" else "no meeting")
    if kind == "mic":
        if status.muted is None:
            return Face(kind, app, "unknown", "press to toggle")
        return Face(kind, app, "muted" if status.muted else "live", "muted" if status.muted else "live")
    if status.camera is None:
        return Face(kind, app, "unknown", "press to toggle")
    return Face(kind, app, "on" if status.camera else "off", "camera on" if status.camera else "camera off")


class Artist:
    """Draws faces with render.js, keeping the last few."""

    def __init__(self, folder, run=subprocess.run):
        self.folder = folder
        self.run = run
        self.cache = collections.OrderedDict()

    def image(self, face, dial=False):
        signature = tuple(face) + (("dial",) if dial else ())
        if signature in self.cache:
            self.cache.move_to_end(signature)
            return signature, self.cache[signature]
        out = os.path.join(self.folder, "dial.png" if dial else "key.png")
        done = self.run(
            [OSASCRIPT, "-l", "JavaScript", os.path.join(HERE, "render.js"), out, "dial" if dial else "key",
             face.kind, face.app, face.state, face.detail],
            capture_output=True, text=True, timeout=DRAW_SECONDS)
        if done.returncode != 0:
            raise MeetingError("drawing the key failed: " + " ".join(done.stderr.split())[-300:])
        with open(out, "rb") as file:
            data = file.read()
        limit = MAX_DIAL_IMAGE if dial else MAX_IMAGE
        if len(data) > limit:
            raise MeetingError("the key image is %d bytes, more than %d" % (len(data), limit))
        image = base64.b64encode(data).decode("ascii")
        self.cache[signature] = image
        while len(self.cache) > 32:
            self.cache.popitem(last=False)
        return signature, image


def control_of(control):
    control = control if isinstance(control, dict) else {}
    return control.get("module"), control.get("index")


class Plugin:
    """Keys on screen, keys held for push to talk, the images sent, and the work queue."""

    def __init__(self, send, mac, artist, start_threads=True, clock=time.monotonic):
        self.send = send
        self.mac = mac
        self.artist = artist
        self.clock = clock
        self.lock = threading.RLock()
        self.poll_ready = threading.Condition(self.lock)
        self.work_ready = threading.Condition(self.lock)
        self.next_id = 1
        self.keys = {}  # key id -> {"kind", "app", "control", "shown", "retries"}
        self.held = {}  # control -> app, for push to talk
        self.waiting = {}
        self.wake = False
        self.logged = {}
        self.work = collections.deque()  # (request or None, callable)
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

    # --- Messages from the app ---

    def handle(self, message):
        kind = message.get("type")
        if kind == "ping":
            self.send({"type": "pong"})
        elif kind == "invoke":
            self.invoke(message)
        elif kind == "event":
            if message.get("action") == "mic" and message.get("gesture") == "released":
                self.release(control_of(message.get("control")))
        elif kind == "check":
            threading.Thread(target=self.check, args=(message,), daemon=True).start()
        elif kind == "appear":
            self.appear(message)
        elif kind == "disappear":
            with self.lock:
                entry = self.keys.pop(message.get("key"), None)
            if entry is not None:
                self.release(entry["control"])  # a held key that leaves the screen sends no release
        elif kind == "reply":
            self.reply(message)

    def appear(self, message):
        key, action = message.get("key"), message.get("action")
        if not key or action not in ("mic", "camera"):
            return
        params = message.get("params")
        app = choice(params, "app", MIC_APPS, "auto") if action == "mic" else \
            choice(params, "app", CAMERA_APPS, "zoom")
        with self.lock:
            self.keys[key] = {"kind": action, "app": app, "control": control_of(message.get("control")),
                              "shown": None, "retries": 0}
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

    def on_screen(self, control):
        with self.lock:
            return any(entry["control"] == control and entry["kind"] == "mic" for entry in self.keys.values())

    def invoke(self, message):
        request = message.get("request")
        action = message.get("action")
        params = message.get("params") or {}
        if action == "camera":
            app = choice(params, "app", CAMERA_APPS, "zoom")
            self.queue(request, lambda: self.mac.toggle_camera(app))
            return
        if action != "mic":
            self.result(request, MeetingError("unknown action %s" % action))
            return
        app = choice(params, "app", MIC_APPS, "auto")
        mode = choice(params, "mode", MODES, "toggle")
        input = message.get("input") if isinstance(message.get("input"), dict) else {}
        control = control_of(input.get("control"))
        if mode == "push_to_talk":
            if input.get("gesture") == "pressed" and self.on_screen(control):
                if app == "teams":
                    self.result(request, MeetingError("push to talk needs Zoom or the Mac's microphone: Teams "
                                                      "does not say whether you are muted"))
                    return
                self.queue(request, lambda: self.talk(control, app))
                return
            # Only a key the app draws for this action is sure to send its release: anywhere else, toggle.
            self.log("push to talk works on a key's Press, with the key drawn by this plugin; elsewhere a press "
                     "mutes or unmutes", once=True)
            mode = "toggle"
        mute = {"toggle": None, "mute": True, "unmute": False}[mode]
        self.queue(request, lambda: self.mac.set_mic(app, mute))

    def talk(self, control, app):
        """Unmutes for push to talk, keeping the app it unmuted, so the release mutes that same one even if "auto"
        would pick another by then (a Zoom meeting started while the key was held)."""
        target = self.mac.mic_target(app, True)
        self.mac.set_mic(target, False)
        with self.lock:
            self.held[control] = target

    def release(self, control):
        with self.lock:
            app = self.held.pop(control, None)
        if app is not None:
            self.queue(None, lambda: self.mac.set_mic(app, True))

    def check(self, message):
        request = message.get("request")
        try:
            budget = CHECK_SECONDS
            timeout_ms = message.get("timeout_ms")
            if isinstance(timeout_ms, (int, float)) and not isinstance(timeout_ms, bool):
                budget = min(budget, timeout_ms / 1000.0)
            budget -= CHECK_MARGIN_SECONDS
            condition = message.get("condition")
            if condition == "in_meeting":
                value = self.mac.zoom(budget).meeting
            elif condition == "muted":
                app = choice(message.get("params"), "app", ("auto", "zoom", "system"), "auto")
                status = self.mac.status(app, budget)
                if not status.meeting:
                    raise MeetingError("Zoom is not in a meeting")
                if status.muted is None:
                    raise MeetingError("Zoom's Meeting menu does not say whether you are muted")
                value = status.muted
            else:
                raise MeetingError("unknown condition %s" % condition)
            self.result(request, value=value)
        except Exception as error:
            self.result(request, error)

    # --- Work, in order ---

    def queue(self, request, work):
        with self.lock:
            self.work.append((request, work))
            self.work_ready.notify()

    def next_work(self, block=True):
        with self.lock:
            while not self.work:
                if not block:
                    return None
                self.work_ready.wait()
            return self.work.popleft()

    def run_item(self, item):
        request, work = item
        try:
            work()
            self.result(request)
        except Exception as error:
            self.result(request, error)
            if request is None:
                self.log("could not mute: %s" % error, once=True)
        time.sleep(AFTER_COMMAND_SECONDS)
        self.refresh()

    def work_loop(self):
        while True:
            self.run_item(self.next_work())

    # --- Key images ---

    def refresh(self):
        with self.lock:
            self.wake = True
            self.poll_ready.notify()

    def poll_once(self):
        with self.lock:
            wanted = sorted({(entry["kind"], entry["app"], entry["control"][0] == DIAL_MODULE)
                             for entry in self.keys.values()})
        statuses, pictures = {}, {}
        for kind, app, dial in wanted:
            if app not in statuses:
                try:
                    statuses[app] = self.mac.status(app)
                except Exception as error:
                    self.log("could not read %s: %s" % (LABELS.get(app, app), error), once=True)
                    statuses[app] = None
            status = statuses[app]
            face = Face(kind, LABELS.get(app, "Meeting"), "error", "see the log") if status is None \
                else face_of(kind, status)
            try:
                pictures[(kind, app, dial)] = self.artist.image(face, dial=dial)
            except Exception as error:
                self.log("could not draw a key: %s" % error, once=True)
        with self.lock:
            due = []
            for key, entry in self.keys.items():
                picture = pictures.get((entry["kind"], entry["app"], entry["control"][0] == DIAL_MODULE))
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
        folder = data
    else:
        folder = tempfile.mkdtemp(prefix="meetingmute-")
        atexit.register(shutil.rmtree, folder, True)
        signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    plugin = Plugin(send, Mac(folder), Artist(folder))
    for line in lines:
        try:
            message = json.loads(line)
        except ValueError:
            continue
        if isinstance(message, dict):
            try:
                plugin.handle(message)
            except Exception as error:
                plugin.log("could not handle a %s message: %s" % (message.get("type"), error), once=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
