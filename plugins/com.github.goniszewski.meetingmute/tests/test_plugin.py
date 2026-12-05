"""Tests for the Meeting Mute plugin. Run: /usr/bin/python3 -m unittest discover -s tests (from the plugin folder).

Zoom, Teams and the input volume are faked, so no test mutes anything. One test draws real keys with render.js.
"""

import base64
import os
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
import plugin  # noqa: E402

plugin.AFTER_COMMAND_SECONDS = 0

KEY = {"module": "m4315", "index": 2}


class Done:
    def __init__(self, returncode=0, stdout="", stderr=""):
        self.returncode, self.stdout, self.stderr = returncode, stdout, stderr


class FakeMac:
    """Stands in for subprocess.run: pgrep and the commands of meeting.applescript."""

    def __init__(self):
        self.processes = set()
        self.in_meeting = True
        self.muted = False
        self.video = False
        self.audio = True  # Zoom joined with audio
        self.level = 60  # input volume; None: the device has none
        self.calls = []
        self.denied = False

    def menu(self):
        """(shortcut key, modifiers, name) of each item; 1 is Command and Shift."""
        items = [("f", "1", "Fullscreen"), ("", "", ""), ("", "", "Keep on top")]
        if self.audio:
            items.append(("A", "1", "Unmute audio" if self.muted else "Mute audio"))
        items.append(("V", "1", "Stop video" if self.video else "Start video"))
        return items

    def listing(self):
        return "menu\t5\n" + "".join("%d\t%s\t%s\t%s\n" % ((n + 1,) + item) for n, item in enumerate(self.menu()))

    def __call__(self, command, **_):
        if command[0] == plugin.PGREP:
            return Done(0 if command[-1] in self.processes else 1)
        args = command[2:]
        self.calls.append(args)
        if self.denied:
            return Done(1, stderr="execution error: System Events got an error: osascript is not allowed assistive "
                                  "access. (-1719)")
        verb = args[0]
        if verb == "zoom-menu":
            return Done(stdout=self.listing() if self.in_meeting else "no_meeting\n")
        if verb == "zoom-click":
            assert args[1] == "5", args
            key, _, _ = self.menu()[int(args[2]) - 1]
            if key == "A":
                self.muted = not self.muted
            elif key == "V":
                self.video = not self.video
            return Done(stdout="ok\n")
        if verb == "input-volume":
            return Done(stdout="none\n" if self.level is None else "%d\n" % self.level)
        if verb == "set-input":
            self.level = int(args[1])
            return Done(stdout="ok\n")
        if verb == "teams-key":
            return Done(stdout="ok\n")
        return Done(1, stderr="unknown command")


class FakeArtist:
    def image(self, face, dial=False):
        return tuple(face) + (dial,), "IMG:%s:%s:%s" % (face.kind, face.app, face.state)


def make():
    fake = FakeMac()
    mac = plugin.Mac(tempfile.mkdtemp(), run=fake)
    sent = []
    return plugin.Plugin(sent.append, mac, FakeArtist(), start_threads=False), sent, fake, mac


def drain(instance):
    while True:
        item = instance.next_work(block=False)
        if item is None:
            return
        instance.run_item(item)


class MacTests(unittest.TestCase):
    def setUp(self):
        _, _, self.fake, self.mac = make()

    def test_zoom_in_a_meeting_says_whether_muted_and_the_camera_is_on(self):
        self.fake.processes.add("zoom.us")
        self.assertEqual(self.mac.zoom(), plugin.Status("zoom", True, False, False))
        self.fake.muted, self.fake.video = True, True
        self.assertEqual(self.mac.zoom(), plugin.Status("zoom", True, True, True))

    def test_zoom_not_running_is_never_asked(self):
        self.assertEqual(self.mac.zoom(), plugin.Status("zoom", False, None, None))
        self.assertEqual(self.fake.calls, [])

    def test_zoom_without_a_meeting(self):
        self.fake.processes.add("zoom.us")
        self.fake.in_meeting = False
        self.assertFalse(self.mac.zoom().meeting)

    def test_zoom_menu_names_are_matched_in_any_case(self):
        self.fake.processes.add("zoom.us")
        self.fake.menu = lambda: [("A", "1", "Mute Audio"), ("V", "1", "Start Video")]
        self.assertEqual(self.mac.zoom(), plugin.Status("zoom", True, False, False))
        self.mac.set_mic("zoom", True)
        self.assertEqual(self.fake.calls[-1], ["zoom-click", "5", "1"])

    def test_zoom_in_another_language_toggles_by_shortcut_but_cannot_tell_the_state(self):
        self.fake.processes.add("zoom.us")
        polish = {"A": "Wycisz", "V": "Uruchom wideo"}
        self.fake.menu = lambda: [("", "", "Pełny ekran"), ("A", "1", polish["A"]), ("V", "1", polish["V"])]
        self.assertEqual(self.mac.zoom(), plugin.Status("zoom", True, None, None))
        self.mac.set_mic("zoom", None)
        self.assertEqual(self.fake.calls[-1], ["zoom-click", "5", "2"])
        self.assertTrue(self.fake.muted)
        self.mac.toggle_camera("zoom")
        self.assertTrue(self.fake.video)
        with self.assertRaisesRegex(plugin.MeetingError, "not in English"):
            self.mac.set_mic("zoom", True)

    def test_auto_mutes_the_macs_microphone_when_zoom_cannot_say_whether_you_are_muted(self):
        self.fake.processes.add("zoom.us")
        self.fake.menu = lambda: [("A", "1", "Wycisz"), ("V", "1", "Uruchom wideo")]
        self.mac.set_mic("auto", True)
        self.assertEqual(self.fake.level, 0)
        self.assertFalse(self.fake.muted)
        self.mac.set_mic("auto", None)  # a toggle still goes to Zoom
        self.assertTrue(self.fake.muted)

    def test_zoom_with_changed_shortcuts_falls_back_to_the_english_names(self):
        self.fake.processes.add("zoom.us")
        self.fake.menu = lambda: [("M", "0", "Mute audio"), ("", "", "Start video")]
        self.assertEqual(self.mac.zoom(), plugin.Status("zoom", True, False, False))
        self.mac.set_mic("zoom", True)
        self.assertEqual(self.fake.calls[-1], ["zoom-click", "5", "1"])

    def test_the_menu_found_is_asked_for_first_next_time(self):
        self.fake.processes.add("zoom.us")
        self.mac.zoom()
        self.mac.zoom()
        self.assertEqual([call for call in self.fake.calls if call[0] == "zoom-menu"], [["zoom-menu"], ["zoom-menu", "5"]])

    def test_zoom_mute_unmute_and_toggle(self):
        self.fake.processes.add("zoom.us")
        self.mac.set_mic("zoom", None)
        self.assertTrue(self.fake.muted)
        self.mac.set_mic("zoom", True)  # already muted: nothing clicked
        self.assertTrue(self.fake.muted)
        self.mac.set_mic("zoom", False)
        self.assertFalse(self.fake.muted)
        self.mac.toggle_camera("zoom")
        self.assertTrue(self.fake.video)

    def test_zoom_without_audio_cannot_toggle(self):
        self.fake.processes.add("zoom.us")
        self.fake.audio = False
        with self.assertRaisesRegex(plugin.MeetingError, "no Mute audio"):
            self.mac.set_mic("zoom", None)

    def test_the_macs_microphone_mutes_and_comes_back_to_its_level(self):
        self.mac.set_mic("system", True)
        self.assertEqual(self.fake.level, 0)
        self.assertTrue(self.mac.system().muted)
        self.mac.set_mic("system", None)
        self.assertEqual(self.fake.level, 60)

    def test_unmuting_without_a_known_level_uses_the_default(self):
        self.fake.level = 0
        self.mac.set_mic("system", False)
        self.assertEqual(self.fake.level, plugin.DEFAULT_LEVEL)

    def test_an_input_without_volume_is_explained(self):
        self.fake.level = None
        with self.assertRaisesRegex(plugin.MeetingError, "no volume"):
            self.mac.set_mic("system", True)

    def test_auto_uses_zoom_in_a_meeting_and_the_mac_otherwise(self):
        self.mac.set_mic("auto", True)
        self.assertEqual(self.fake.level, 0)
        self.fake.processes.add("zoom.us")
        self.mac.set_mic("auto", True)
        self.assertTrue(self.fake.muted)
        self.assertEqual(self.mac.status("auto").app, "zoom")

    def test_teams_toggles_by_shortcut_only(self):
        with self.assertRaisesRegex(plugin.MeetingError, "not running"):
            self.mac.set_mic("teams", None)
        self.fake.processes.add("MSTeams")
        self.mac.set_mic("teams", None)
        self.assertEqual(self.fake.calls[-1], ["teams-key", "m"])
        self.mac.toggle_camera("teams")
        self.assertEqual(self.fake.calls[-1], ["teams-key", "o"])
        with self.assertRaisesRegex(plugin.MeetingError, "only toggle"):
            self.mac.set_mic("teams", True)

    def test_a_missing_permission_is_explained(self):
        self.fake.processes.add("zoom.us")
        self.fake.denied = True
        with self.assertRaisesRegex(plugin.MeetingError, "Accessibility"):
            self.mac.zoom()


class PluginTests(unittest.TestCase):
    def setUp(self):
        self.plugin, self.sent, self.fake, self.mac = make()
        self.fake.processes.add("zoom.us")

    def results(self):
        return [m for m in self.sent if m["type"] == "result"]

    def images(self):
        return [m["image"] for m in self.sent if m["type"] == "set_image"]

    def invoke(self, request, action="mic", gesture="pressed", **params):
        self.plugin.handle({"type": "invoke", "request": request, "action": action, "params": params,
                            "input": {"gesture": gesture, "control": KEY}})

    def appear(self, key="k1", action="mic", control=KEY, **params):
        self.plugin.handle({"type": "appear", "key": key, "action": action, "params": params, "control": control})

    def test_a_press_toggles_and_is_answered_once_done(self):
        self.invoke(1, app="zoom")
        self.assertEqual(self.results(), [])
        drain(self.plugin)
        self.assertTrue(self.fake.muted)
        self.assertEqual(self.results(), [{"type": "result", "request": 1, "ok": True}])

    def test_a_failure_fails_the_press(self):
        self.fake.in_meeting = False
        self.invoke(2, app="zoom", mode="mute")
        drain(self.plugin)
        self.assertEqual(self.results()[0]["ok"], False)
        self.assertIn("not in a meeting", self.results()[0]["error"])

    def test_push_to_talk_unmutes_while_held_on_a_drawn_key(self):
        self.fake.muted = True
        self.appear(app="zoom", mode="push_to_talk")
        self.invoke(3, app="zoom", mode="push_to_talk")
        drain(self.plugin)
        self.assertFalse(self.fake.muted)
        self.plugin.handle({"type": "event", "action": "mic", "params": {}, "gesture": "released", "control": KEY})
        drain(self.plugin)
        self.assertTrue(self.fake.muted)

    def test_a_held_key_that_leaves_the_screen_mutes_again(self):
        self.fake.muted = True
        self.appear(app="zoom", mode="push_to_talk")
        self.invoke(4, app="zoom", mode="push_to_talk")
        drain(self.plugin)
        self.plugin.handle({"type": "disappear", "key": "k1"})
        drain(self.plugin)
        self.assertTrue(self.fake.muted)

    def test_push_to_talk_mutes_on_release_what_it_unmuted(self):
        self.fake.processes.discard("zoom.us")
        self.mac.set_mic("system", True)
        self.appear(app="auto", mode="push_to_talk")
        self.invoke(12, app="auto", mode="push_to_talk")
        drain(self.plugin)
        self.assertEqual(self.fake.level, 60)
        self.fake.processes.add("zoom.us")  # a Zoom meeting starts while the key is held
        self.plugin.handle({"type": "event", "action": "mic", "params": {}, "gesture": "released", "control": KEY})
        drain(self.plugin)
        self.assertEqual(self.fake.level, 0)
        self.assertFalse(self.fake.muted)

    def test_push_to_talk_off_screen_toggles_and_says_so(self):
        self.invoke(5, app="zoom", mode="push_to_talk")
        drain(self.plugin)
        self.assertTrue(self.fake.muted)
        self.assertTrue(any("push to talk" in m.get("message", "") for m in self.sent if m["type"] == "log"))

    def test_push_to_talk_is_refused_for_teams(self):
        self.appear(app="teams", mode="push_to_talk")
        self.invoke(6, app="teams", mode="push_to_talk")
        self.assertEqual(self.results()[0]["ok"], False)

    def test_a_release_without_a_held_press_does_nothing(self):
        self.plugin.handle({"type": "event", "action": "mic", "params": {}, "gesture": "released", "control": KEY})
        self.assertIsNone(self.plugin.next_work(block=False))

    def test_the_camera_toggles(self):
        self.invoke(7, action="camera", app="zoom")
        drain(self.plugin)
        self.assertTrue(self.fake.video)

    def test_conditions(self):
        self.fake.muted = True
        self.plugin.check({"type": "check", "request": 8, "condition": "muted", "params": {"app": "zoom"}})
        self.plugin.check({"type": "check", "request": 9, "condition": "in_meeting", "params": {}})
        self.plugin.check({"type": "check", "request": 10, "condition": "muted", "params": {"app": "system"}})
        self.assertEqual([(r["request"], r["value"]) for r in self.results()], [(8, True), (9, True), (10, False)])

    def test_a_muted_check_outside_a_meeting_fails(self):
        self.fake.in_meeting = False
        self.plugin.check({"type": "check", "request": 11, "condition": "muted", "params": {"app": "zoom"}})
        self.assertFalse(self.results()[0]["ok"])

    def test_keys_show_the_state_and_redraw_when_it_changes(self):
        self.appear(app="zoom")
        self.appear(key="k2", action="camera", app="zoom")
        self.plugin.poll_once()
        self.assertEqual(sorted(self.images()), ["IMG:camera:Zoom:off", "IMG:mic:Zoom:live"])
        self.plugin.poll_once()
        self.assertEqual(len(self.images()), 2)
        self.fake.muted = True
        self.plugin.poll_once()
        self.assertEqual(self.images()[-1], "IMG:mic:Zoom:muted")

    def test_keys_without_a_meeting_and_for_teams(self):
        self.fake.in_meeting = False
        self.appear(app="zoom")
        self.appear(key="k2", app="teams", control={"module": "m4315", "index": 3})
        self.plugin.poll_once()
        self.assertEqual(sorted(self.images()), ["IMG:mic:Teams:idle", "IMG:mic:Zoom:idle"])
        self.fake.processes.add("MSTeams")
        self.plugin.poll_once()
        self.assertEqual(self.images()[-1], "IMG:mic:Teams:unknown")

    def test_an_unreadable_state_shows_an_error_and_is_logged(self):
        self.fake.denied = True
        self.appear(app="zoom")
        self.plugin.poll_once()
        self.assertEqual(self.images(), ["IMG:mic:Zoom:error"])
        self.assertTrue(any("Accessibility" in m.get("message", "") for m in self.sent if m["type"] == "log"))


class ManifestTests(unittest.TestCase):
    def test_choices_match_the_plugin(self):
        import json
        with open(os.path.join(plugin.HERE, "plugin.json")) as file:
            manifest = json.load(file)
        actions = {action["id"]: action for action in manifest["actions"]}
        params = {param["id"]: param for param in actions["mic"]["params"]}
        self.assertEqual(tuple(c["id"] for c in params["app"]["choices"]), plugin.MIC_APPS)
        self.assertEqual(tuple(c["id"] for c in params["mode"]["choices"]), plugin.MODES)
        camera = actions["camera"]["params"][0]
        self.assertEqual(tuple(c["id"] for c in camera["choices"]), plugin.CAMERA_APPS)


@unittest.skipUnless(sys.platform == "darwin" and os.path.exists(plugin.OSASCRIPT), "needs macOS")
class RenderTests(unittest.TestCase):
    def test_every_face_draws_on_a_key_and_the_dial(self):
        artist = plugin.Artist(tempfile.mkdtemp())
        for kind in ("mic", "camera"):
            for state in ("muted", "live", "on", "off", "idle", "unknown", "error"):
                for dial in (False, True):
                    _, image = artist.image(plugin.Face(kind, "Zoom", state, state), dial=dial)
                    data = base64.b64decode(image)
                    self.assertTrue(data.startswith(b"\x89PNG"))
                    self.assertEqual(int.from_bytes(data[16:20], "big"), 240 if dial else 72)


@unittest.skipUnless(sys.platform == "darwin" and os.path.exists(plugin.OSASCRIPT), "needs macOS")
class ScriptTests(unittest.TestCase):
    def test_the_script_compiles(self):
        done = subprocess.run(["/usr/bin/osacompile", "-o", os.path.join(tempfile.mkdtemp(), "m.scpt"),
                               plugin.SCRIPT], capture_output=True, text=True)
        self.assertEqual(done.returncode, 0, done.stderr)


if __name__ == "__main__":
    unittest.main()
