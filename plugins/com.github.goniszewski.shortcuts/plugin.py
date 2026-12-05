"""Shortcuts: an OpenStreamHub plugin that runs the shortcuts of the macOS Shortcuts app from a key, using only the
Python standard library and Apple's `shortcuts` command.

Action "run": runs a shortcut by its name, optionally with text as its input, and either waits for it to finish (the
press then succeeds or fails with it) or answers once it has started. Its output can go to the profile variable
`shortcut_output`. Its key shows the shortcut's name and what its last run did: running, done or failed, and "not
found" for a name the Shortcuts app does not have (the log then names the closest ones).

Condition "answers_yes": runs a shortcut and reads its output as yes (true, yes, on, 1) or no (false, no, off, 0, or
nothing at all). Any other answer fails the check.

Keys are drawn by render.js with AppKit, through osascript. Fields it does not know, in any message, are ignored.
"""

import atexit
import base64
import collections
import difflib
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
SHORTCUTS = "/usr/bin/shortcuts"
OSASCRIPT = "/usr/bin/osascript"
MAX_IMAGE = 32 * 1024
MAX_DIAL_IMAGE = 40 * 1024
DIAL_MODULE = "m131e"
LIST_SECONDS = 10.0
LIST_FRESH_SECONDS = 30.0  # how long a list of the shortcuts is trusted
# The most shortcut names offered to the editor; the app keeps at most 500.
MAX_SUGGESTIONS = 500
MAX_LINE = 64 * 1024  # the longest line the app takes
RUN_SECONDS = 600.0  # the longest a shortcut that is not waited for may run before it is stopped
DEFAULT_PRESS_SECONDS = 15.0
CHECK_SECONDS = 3.0
MARGIN_SECONDS = 0.3
SHOW_DONE_SECONDS = 3.0
SHOW_FAILED_SECONDS = 6.0
POLL_SECONDS = 1.0
DRAW_SECONDS = 10.0
IMAGE_RETRIES = 3
LOG_REPEAT_SECONDS = 60.0
MAX_INPUT = 64 * 1024
MAX_VARIABLE = 1024
OUTPUT_VARIABLE = "shortcut_output"
YES = ("true", "yes", "on", "1")
NO = ("false", "no", "off", "0", "")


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


class ShortcutError(Exception):
    pass


def text_param(params, name):
    value = (params or {}).get(name)
    return value.strip() if isinstance(value, str) else ""


def flag(params, name, default):
    value = (params or {}).get(name, default)
    return value if isinstance(value, bool) else default


def budget_of(message, cap):
    """Seconds this request may take: what the app says is left, less a margin, at most `cap`."""
    budget = cap
    timeout_ms = message.get("timeout_ms")
    if isinstance(timeout_ms, (int, float)) and not isinstance(timeout_ms, bool):
        budget = min(budget, timeout_ms / 1000.0)
    return max(0.1, budget - MARGIN_SECONDS)


def answer_of(output):
    """A shortcut's output as yes or no."""
    word = " ".join((output or "").split()).lower().rstrip(".!")
    if word in YES:
        return True
    if word in NO:
        return False
    raise ShortcutError("the shortcut answered %r, not yes or no" % word[:80])


def explain(stderr, name):
    text = " ".join((stderr or "").split())
    if text.lower().startswith("error:"):
        text = text[len("error:"):].strip()
    lowered = text.lower()
    if "couldn" in lowered and "find" in lowered and "shortcut" in lowered:
        return "the Shortcuts app has no shortcut named %r" % name
    return text[-300:] or "the shortcut failed"


class Mac:
    """Lists and runs shortcuts. `run` is subprocess.run and `popen` subprocess.Popen, replaced in tests."""

    def __init__(self, run=subprocess.run, popen=subprocess.Popen, clock=time.monotonic):
        self.run = run
        self.popen = popen
        self.clock = clock
        self.lock = threading.Lock()
        self.listed = None  # (when, names)

    def names(self, fresh=False):
        with self.lock:
            if not fresh and self.listed and self.clock() - self.listed[0] < LIST_FRESH_SECONDS:
                return self.listed[1]
        done = self.run([SHORTCUTS, "list"], capture_output=True, text=True, timeout=LIST_SECONDS)
        if done.returncode != 0:
            raise ShortcutError("the shortcuts could not be listed: " + explain(done.stderr, ""))
        names = [line.strip() for line in done.stdout.splitlines() if line.strip()]
        with self.lock:
            self.listed = (self.clock(), names)
        return names

    def known(self, name):
        """Whether the Shortcuts app has `name` (as the app matches names: letter case aside), or None when unknown."""
        try:
            names = self.names()
        except Exception:
            return None
        lowered = name.lower()
        return any(entry.lower() == lowered for entry in names)

    def closest(self, name):
        try:
            names = self.names()
        except Exception:
            return []
        by_lower = {entry.lower(): entry for entry in names}
        return [by_lower[match] for match in difflib.get_close_matches(name.lower(), list(by_lower), n=3, cutoff=0.5)]

    def command(self, name, text):
        command = [SHORTCUTS, "run", name, "--output-path", "-", "--output-type", "public.plain-text"]
        if text:
            command[3:3] = ["--input-path", "-"]
        return command

    def run_shortcut(self, name, text, seconds):
        """Runs `name` to the end and returns its output as text."""
        try:
            done = self.run(self.command(name, text), input=text or "", capture_output=True, text=True,
                            timeout=seconds)
        except subprocess.TimeoutExpired:
            raise ShortcutError("the shortcut did not finish within %.0f seconds (for a long one, turn off Wait for it to finish)" % seconds)
        if done.returncode != 0:
            raise ShortcutError(explain(done.stderr, name))
        return done.stdout

    def start_shortcut(self, name, text):
        """Starts `name` and returns the running process."""
        process = self.popen(self.command(name, text), stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                             stderr=subprocess.PIPE, text=True)
        return process


# What a key shows. state: ready, running, done, failed, missing (no such shortcut), error (could not tell).
Face = collections.namedtuple("Face", "name state detail")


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
        done = self.run([OSASCRIPT, "-l", "JavaScript", os.path.join(HERE, "render.js"), out,
                         "dial" if dial else "key", face.name, face.state, face.detail],
                        capture_output=True, text=True, timeout=DRAW_SECONDS)
        if done.returncode != 0:
            raise ShortcutError("drawing the key failed: " + " ".join(done.stderr.split())[-300:])
        with open(out, "rb") as file:
            data = file.read()
        limit = MAX_DIAL_IMAGE if dial else MAX_IMAGE
        if len(data) > limit:
            raise ShortcutError("the key image is %d bytes, more than %d" % (len(data), limit))
        image = base64.b64encode(data).decode("ascii")
        self.cache[signature] = image
        while len(self.cache) > 32:
            self.cache.popitem(last=False)
        return signature, image


def control_of(control):
    control = control if isinstance(control, dict) else {}
    return control.get("module"), control.get("index")


class Plugin:
    """Keys on screen, the shortcuts running and how their last runs went, and the images sent."""

    def __init__(self, send, mac, artist, start_threads=True, clock=time.monotonic):
        self.send = send
        self.mac = mac
        self.artist = artist
        self.clock = clock
        self.start_threads = start_threads
        self.lock = threading.RLock()
        self.poll_ready = threading.Condition(self.lock)
        self.next_id = 1
        self.keys = {}  # key id -> {"name", "control", "shown", "retries"}
        self.running = set()  # lower-cased names of shortcuts running now
        self.last = {}  # lower-cased name -> (state, detail, until)
        self.waiting = {}
        self.wake = False
        self.logged = {}
        if start_threads:
            threading.Thread(target=self.poll_loop, daemon=True).start()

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

    def spawn(self, target, *args):
        if self.start_threads:
            threading.Thread(target=target, args=args, daemon=True).start()
        else:
            target(*args)

    # --- Messages from the app ---

    def handle(self, message):
        kind = message.get("type")
        if kind == "ping":
            self.send({"type": "pong"})
        elif kind == "invoke":
            self.invoke(message)
        elif kind == "check":
            self.spawn(self.check, message)
        elif kind == "lookup":
            self.spawn(self.lookup, message)
        elif kind == "appear":
            self.appear(message)
        elif kind == "disappear":
            with self.lock:
                self.keys.pop(message.get("key"), None)
        elif kind == "reply":
            self.reply(message)

    def appear(self, message):
        key = message.get("key")
        if not key or message.get("action") != "run":
            return
        with self.lock:
            self.keys[key] = {"name": text_param(message.get("params"), "name"),
                              "control": control_of(message.get("control")), "shown": None, "retries": 0}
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

    def not_found(self, name):
        error = "the Shortcuts app has no shortcut named %r" % name
        closest = self.mac.closest(name)
        if closest:
            error += " (did you mean %s?)" % ", ".join(repr(entry) for entry in closest)
        return ShortcutError(error)

    def invoke(self, message):
        request = message.get("request")
        if message.get("action") != "run":
            self.result(request, ShortcutError("unknown action %s" % message.get("action")))
            return
        params = message.get("params") or {}
        name = text_param(params, "name")
        text = params.get("input") if isinstance(params.get("input"), str) else ""
        if not name:
            self.result(request, ShortcutError("no shortcut name is set"))
            return
        if len(text.encode("utf-8")) > MAX_INPUT:
            self.result(request, ShortcutError("the input is more than %d bytes" % MAX_INPUT))
            return
        keep = flag(params, "keep_output", False)
        wait = flag(params, "wait", True)
        deadline = self.clock() + budget_of(message, DEFAULT_PRESS_SECONDS)
        # Listing the shortcuts can take a moment, so the rest runs beside the reading of messages.
        self.spawn(self.start, request, name, text, wait, deadline, keep)

    def start(self, request, name, text, wait, deadline, keep):
        if self.mac.known(name) is False:
            try:
                self.mac.names(fresh=True)  # a shortcut made since the last list
            except Exception:
                pass
            if self.mac.known(name) is False:
                error = self.not_found(name)
                self.finished(name, "failed", "not found")
                self.result(request, error)
                return
        if self.clock() >= deadline:
            # Listing the shortcuts took the press's whole time: the app has failed it, so nothing may start now.
            self.result(request, ShortcutError("the press ran out of time before %r could start" % name))
            return
        with self.lock:
            busy = name.lower() in self.running
            if not busy:
                self.running.add(name.lower())
        if busy:
            self.result(request, ShortcutError("%r is still running from an earlier press" % name))
            return
        self.refresh()
        if wait:
            self.run_waited(request, name, text, max(0.1, deadline - self.clock()), keep)
        else:
            self.run_started(request, name, text, keep)

    def run_waited(self, request, name, text, seconds, keep):
        try:
            output = self.mac.run_shortcut(name, text, seconds)
        except Exception as error:
            self.finished(name, "failed", "failed")
            self.result(request, error)
            return
        self.finished(name, "done", "done")
        if keep:
            self.keep(output)
        self.result(request)

    def run_started(self, request, name, text, keep):
        try:
            process = self.mac.start_shortcut(name, text)
        except Exception as error:
            self.finished(name, "failed", "failed")
            self.result(request, ShortcutError("the shortcut could not be started: %s" % error))
            return
        self.result(request)
        try:
            output, stderr = process.communicate(text or "", timeout=RUN_SECONDS)
        except subprocess.TimeoutExpired:
            process.kill()
            process.communicate()
            self.finished(name, "failed", "too long")
            self.log("%r ran for more than %.0f seconds and was stopped" % (name, RUN_SECONDS))
            return
        if process.returncode != 0:
            self.finished(name, "failed", "failed")
            self.log("%r failed: %s" % (name, explain(stderr, name)))
            return
        self.finished(name, "done", "done")
        if keep:
            self.keep(output)

    def keep(self, output):
        value = (output or "").strip()
        encoded = value.encode("utf-8")
        if len(encoded) > MAX_VARIABLE:
            value = encoded[:MAX_VARIABLE].decode("utf-8", "ignore")
            self.log("the shortcut's output was cut to %d bytes for %s" % (MAX_VARIABLE, OUTPUT_VARIABLE), once=True)
        self.request({"type": "set_variable", "name": OUTPUT_VARIABLE, "value": value})

    def finished(self, name, state, detail):
        until = self.clock() + (SHOW_DONE_SECONDS if state == "done" else SHOW_FAILED_SECONDS)
        with self.lock:
            self.running.discard(name.lower())
            self.last[name.lower()] = (state, detail, until)
        self.refresh()

    def lookup(self, message):
        """The editor's suggestions for a shortcut's name: every shortcut, freshly listed."""
        request = message.get("request")
        try:
            if message.get("param") != "name":
                raise ShortcutError("no suggestions for %s" % message.get("param"))
            names = self.mac.names(fresh=True)
            self.send(suggestions_message(request, [{"value": name} for name in names]))
        except Exception as error:
            self.result(request, error)

    def check(self, message):
        request = message.get("request")
        try:
            if message.get("condition") != "answers_yes":
                raise ShortcutError("unknown condition %s" % message.get("condition"))
            params = message.get("params") or {}
            name = text_param(params, "name")
            if not name:
                raise ShortcutError("no shortcut name is set")
            text = params.get("input") if isinstance(params.get("input"), str) else ""
            output = self.mac.run_shortcut(name, text, budget_of(message, CHECK_SECONDS))
            self.result(request, value=answer_of(output))
        except Exception as error:
            self.result(request, error)

    # --- Key images ---

    def face(self, name):
        if not name:
            return Face("Shortcut", "error", "no name set")
        lowered = name.lower()
        with self.lock:
            if lowered in self.running:
                return Face(name, "running", "running")
            last = self.last.get(lowered)
            if last is not None and self.clock() < last[2]:
                return Face(name, last[0], last[1])
        known = self.mac.known(name)
        if known is False:
            return Face(name, "missing", "not found")
        return Face(name, "ready", "")

    def refresh(self):
        with self.lock:
            self.wake = True
            self.poll_ready.notify()

    def poll_once(self):
        with self.lock:
            wanted = sorted({(entry["name"], entry["control"][0] == DIAL_MODULE) for entry in self.keys.values()})
            moment = self.clock()
            for name in [name for name, last in self.last.items() if moment >= last[2]]:
                del self.last[name]
        pictures = {}
        for name, dial in wanted:
            face = self.face(name)
            if face.state == "missing":
                closest = self.mac.closest(name)
                self.log("no shortcut is named %r%s" % (name, " (did you mean %s?)" % ", ".join(
                    repr(entry) for entry in closest) if closest else ""), once=True)
            try:
                pictures[(name, dial)] = self.artist.image(face, dial=dial)
            except Exception as error:
                self.log("could not draw a key: %s" % error, once=True)
        with self.lock:
            due = []
            for key, entry in self.keys.items():
                picture = pictures.get((entry["name"], entry["control"][0] == DIAL_MODULE))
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
            try:
                self.poll_once()
            except Exception as error:
                self.log("could not update the keys: %s" % error, once=True)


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
        folder = tempfile.mkdtemp(prefix="shortcuts-")
        atexit.register(shutil.rmtree, folder, True)
        signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    plugin = Plugin(send, Mac(), Artist(folder))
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
