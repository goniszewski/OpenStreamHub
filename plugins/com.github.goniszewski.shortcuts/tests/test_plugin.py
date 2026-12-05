"""Tests for the Shortcuts plugin. Run: /usr/bin/python3 -m unittest discover -s tests (from the plugin folder).

The `shortcuts` command is faked, so no test runs a shortcut. One test draws real keys with render.js (macOS only).
"""

import json
import base64
import os
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
import plugin  # noqa: E402

KEY = {"module": "m4315", "index": 2}


class Done:
    def __init__(self, returncode=0, stdout="", stderr=""):
        self.returncode, self.stdout, self.stderr = returncode, stdout, stderr


class Clock:
    def __init__(self):
        self.now = 100.0

    def __call__(self):
        return self.now


class FakeProcess:
    def __init__(self, shortcuts, command):
        self.shortcuts, self.command, self.returncode = shortcuts, command, None
        self.killed = False

    def communicate(self, input=None, timeout=None):
        if self.shortcuts.hang and not self.killed:
            raise subprocess.TimeoutExpired(self.command, timeout)
        done = self.shortcuts.answer(self.command, input)
        self.returncode = -9 if self.killed else done.returncode
        return done.stdout, done.stderr

    def kill(self):
        self.killed = True


class FakeShortcuts:
    """Stands in for subprocess.run and subprocess.Popen on the `shortcuts` command."""

    def __init__(self, names=("Lights off", "Is it dark", "Echo")):
        self.names = list(names)
        self.outputs = {"Lights off": "", "Is it dark": "Yes\n", "Echo": None}
        self.failing = set()
        self.calls = []
        self.lists = 0
        self.hang = False
        self.timeout = False

    def answer(self, command, input):
        if command[1] == "list":
            self.lists += 1
            return Done(stdout="".join(name + "\n" for name in self.names))
        name = command[2]
        match = next((entry for entry in self.names if entry.lower() == name.lower()), None)
        if match is None:
            return Done(1, stderr="Error: Couldn’t find shortcut “%s”" % name)
        if match in self.failing:
            return Done(1, stderr="Error: The action “Set Focus” could not run.")
        output = self.outputs.get(match)
        return Done(stdout=input if output is None else output)

    def __call__(self, command, input=None, timeout=None, **_):
        self.calls.append((command, input))
        if self.timeout and command[1] == "run":
            raise subprocess.TimeoutExpired(command, timeout)
        return self.answer(command, input)

    def popen(self, command, **_):
        self.calls.append((command, None))
        return FakeProcess(self, command)


class FakeArtist:
    def __init__(self):
        self.drawn = []

    def image(self, face, dial=False):
        self.drawn.append((face, dial))
        return tuple(face) + (dial,), "IMG:" + "|".join(face)


class PluginTest(unittest.TestCase):
    def setUp(self):
        self.clock = Clock()
        self.fake = FakeShortcuts()
        self.mac = plugin.Mac(run=self.fake, popen=self.fake.popen, clock=self.clock)
        self.artist = FakeArtist()
        self.sent = []
        self.plugin = plugin.Plugin(self.sent.append, self.mac, self.artist, start_threads=False, clock=self.clock)

    def press(self, request=1, timeout_ms=15000, **params):
        self.plugin.handle({"type": "invoke", "request": request, "action": "run", "params": params,
                            "timeout_ms": timeout_ms, "input": {"gesture": "pressed", "control": KEY}})

    def results(self):
        return [message for message in self.sent if message["type"] == "result"]

    def logs(self):
        return [message["message"] for message in self.sent if message["type"] == "log"]

    def images(self):
        return [message["image"] for message in self.sent if message["type"] == "set_image"]


class RunTests(PluginTest):
    def test_a_press_runs_the_shortcut_and_succeeds_with_it(self):
        self.press(name="Lights off")
        self.assertEqual(self.results(), [{"type": "result", "request": 1, "ok": True}])
        command, given = self.fake.calls[-1]
        self.assertEqual(command, [plugin.SHORTCUTS, "run", "Lights off", "--output-path", "-", "--output-type",
                                   "public.plain-text"])
        self.assertEqual(given, "")

    def test_text_input_goes_in_on_stdin(self):
        self.press(name="Echo", input="hello")
        command, given = self.fake.calls[-1]
        self.assertEqual(command[3:5], ["--input-path", "-"])
        self.assertEqual(given, "hello")

    def test_a_failing_shortcut_fails_the_press_with_its_reason(self):
        self.fake.failing.add("Lights off")
        self.press(name="Lights off")
        result = self.results()[0]
        self.assertFalse(result["ok"])
        self.assertIn("Set Focus", result["error"])
        self.assertEqual(self.plugin.face("Lights off"), plugin.Face("Lights off", "failed", "failed"))

    def test_an_unknown_name_names_the_closest_and_is_not_run(self):
        self.press(name="Lights of")
        result = self.results()[0]
        self.assertFalse(result["ok"])
        self.assertIn("no shortcut named 'Lights of'", result["error"])
        self.assertIn("did you mean 'Lights off'", result["error"])
        self.assertFalse(any(command[1] == "run" for command, _ in self.fake.calls))
        self.assertEqual(self.fake.lists, 2)  # listed again in case it was just made

    def test_a_shortcut_made_since_the_last_list_is_found(self):
        self.mac.names()
        self.fake.names.append("New one")
        self.fake.outputs["New one"] = ""
        self.press(name="New one")
        self.assertTrue(self.results()[0]["ok"])

    def test_names_match_without_regard_to_letter_case(self):
        self.press(name="lights OFF")
        self.assertTrue(self.results()[0]["ok"])

    def test_no_name_fails_at_once(self):
        self.press(name="  ")
        self.assertEqual(self.results()[0]["error"], "no shortcut name is set")
        self.assertEqual(self.fake.calls, [])

    def test_a_second_press_while_it_runs_is_refused(self):
        self.plugin.running.add("lights off")
        self.press(name="Lights off")
        self.assertIn("still running", self.results()[0]["error"])

    def test_nothing_starts_once_the_press_has_run_out_of_time(self):
        clock = self.clock
        listing = self.fake.answer

        def slow(command, input):
            if command[1] == "list":
                clock.now += 20  # a list slower than the press's whole time
            return listing(command, input)
        self.fake.answer = slow
        for wait in (True, False):
            self.press(request=1 if wait else 2, name="Lights off", wait=wait)
            self.mac.listed = None
        self.assertEqual([result["error"] for result in self.results()],
                         ["the press ran out of time before 'Lights off' could start"] * 2)
        self.assertFalse(any(command[1] == "run" for command, _ in self.fake.calls))
        self.assertEqual(self.plugin.running, set())

    def test_the_wait_is_cut_to_what_the_press_has_left(self):
        self.fake.timeout = True
        self.press(name="Lights off", timeout_ms=2000)
        self.assertIn("did not finish within 2 seconds", self.results()[0]["error"])
        self.assertNotIn("lights off", self.plugin.running)

    def test_without_waiting_the_press_succeeds_once_started_and_the_key_follows_the_run(self):
        self.press(name="Lights off", wait=False)
        self.assertTrue(self.results()[0]["ok"])
        self.assertEqual(self.plugin.face("Lights off").state, "done")
        self.fake.failing.add("Lights off")
        self.press(request=2, name="Lights off", wait=False)
        self.assertTrue(self.results()[1]["ok"])
        self.assertEqual(self.plugin.face("Lights off").state, "failed")
        self.assertIn("'Lights off' failed: The action “Set Focus” could not run.", self.logs())

    def test_a_shortcut_not_waited_for_is_stopped_after_the_longest_run(self):
        self.fake.hang = True
        self.press(name="Lights off", wait=False)
        self.assertTrue(self.results()[0]["ok"])
        self.assertEqual(self.plugin.face("Lights off"), plugin.Face("Lights off", "failed", "too long"))

    def test_output_can_go_to_the_variable(self):
        self.press(name="Echo", input="  dusk \n", keep_output=True)
        variables = [message for message in self.sent if message["type"] == "set_variable"]
        self.assertEqual(len(variables), 1)
        self.assertEqual((variables[0]["name"], variables[0]["value"]), ("shortcut_output", "dusk"))

    def test_long_output_is_cut_for_the_variable(self):
        self.press(name="Echo", input="é" * 2000, keep_output=True)
        value = [message for message in self.sent if message["type"] == "set_variable"][0]["value"]
        self.assertLessEqual(len(value.encode("utf-8")), plugin.MAX_VARIABLE)
        self.assertTrue(value.startswith("éé"))

    def test_output_is_left_alone_unless_asked(self):
        self.press(name="Echo", input="dusk")
        self.assertFalse(any(message["type"] == "set_variable" for message in self.sent))


class CheckTests(PluginTest):
    def check(self, name, timeout_ms=3000):
        self.plugin.handle({"type": "check", "request": 9, "condition": "answers_yes", "params": {"name": name},
                            "timeout_ms": timeout_ms})
        return self.results()[-1]

    def test_yes_and_no_answers(self):
        self.assertEqual(self.check("Is it dark")["value"], True)
        for output, value in (("no", False), ("", False), ("1", True), ("False.", False), ("ON\n", True)):
            self.fake.outputs["Is it dark"] = output
            self.assertEqual(self.check("Is it dark")["value"], value, output)

    def test_any_other_answer_fails_the_check(self):
        self.fake.outputs["Is it dark"] = "maybe"
        result = self.check("Is it dark")
        self.assertFalse(result["ok"])
        self.assertIn("'maybe', not yes or no", result["error"])

    def test_a_check_keeps_within_its_time(self):
        self.fake.timeout = True
        self.assertIn("did not finish within 3 seconds", self.check("Is it dark", timeout_ms=10000)["error"])


class KeyTests(PluginTest):
    def appear(self, name, key="k1", control=KEY):
        self.plugin.handle({"type": "appear", "key": key, "action": "run", "params": {"name": name},
                            "control": control})
        self.plugin.poll_once()

    def test_a_key_shows_its_shortcut_ready(self):
        self.appear("Lights off")
        self.assertEqual(self.images(), ["IMG:Lights off|ready|"])

    def test_a_missing_shortcut_shows_and_logs_the_closest_once(self):
        self.appear("Ligts off")
        self.plugin.poll_once()
        self.assertEqual(self.images(), ["IMG:Ligts off|missing|not found"])
        self.assertEqual(self.logs(), ["no shortcut is named 'Ligts off' (did you mean 'Lights off'?)"])

    def test_the_key_shows_running_then_done_for_a_while_then_ready(self):
        self.appear("Lights off")
        self.plugin.running.add("lights off")
        self.plugin.poll_once()
        self.plugin.running.discard("lights off")
        self.plugin.finished("Lights off", "done", "done")
        self.plugin.poll_once()
        self.clock.now += plugin.SHOW_DONE_SECONDS + 0.1
        self.plugin.poll_once()
        self.assertEqual(self.images(), ["IMG:Lights off|ready|", "IMG:Lights off|running|running",
                                         "IMG:Lights off|done|done", "IMG:Lights off|ready|"])

    def test_the_dial_gets_its_own_picture_and_a_refused_one_is_sent_again(self):
        self.appear("Lights off", key="d1", control={"module": "m131e", "index": 0})
        self.assertEqual(self.artist.drawn[-1][1], True)
        sent = [message for message in self.sent if message["type"] == "set_image"][-1]
        self.plugin.handle({"type": "reply", "id": sent["id"], "ok": False, "error": "busy"})
        self.plugin.poll_once()
        self.assertEqual(len(self.images()), 2)

    def test_a_key_that_leaves_is_not_drawn(self):
        self.appear("Lights off")
        self.plugin.handle({"type": "disappear", "key": "k1"})
        self.plugin.finished("Lights off", "done", "done")
        self.plugin.poll_once()
        self.assertEqual(len(self.images()), 1)

    def test_the_list_is_read_at_most_every_half_minute(self):
        self.appear("Lights off")
        for _ in range(5):
            self.plugin.poll_once()
        self.assertEqual(self.fake.lists, 1)
        self.clock.now += plugin.LIST_FRESH_SECONDS + 1
        self.plugin.poll_once()
        self.assertEqual(self.fake.lists, 2)


class LookupTests(PluginTest):
    def test_the_editor_is_offered_every_shortcut_freshly_listed(self):
        self.mac.names()
        self.fake.names.append("New one")
        self.plugin.handle({"type": "lookup", "request": 5, "action": "run", "param": "name", "params": {}})
        self.assertEqual(self.results(), [{"type": "result", "request": 5, "ok": True, "values": [
            {"value": "Lights off"}, {"value": "Is it dark"}, {"value": "Echo"}, {"value": "New one"}]}])
        self.assertEqual(self.fake.lists, 2)

    def test_long_names_are_cut_to_what_fits_in_one_line(self):
        self.fake.names = ["Shortcut number %03d with a long name ✓ %s" % (index, "x" * 120) for index in range(500)]
        self.plugin.handle({"type": "lookup", "request": 8, "action": "run", "param": "name", "params": {}})
        answer = self.results()[-1]
        self.assertLessEqual(len((json.dumps(answer) + "\n").encode("utf-8")), plugin.MAX_LINE)
        self.assertGreater(len(answer["values"]), 100)
        self.assertLess(len(answer["values"]), 500)

    def test_a_list_that_fails_or_another_field_is_refused(self):
        self.plugin.handle({"type": "lookup", "request": 6, "action": "run", "param": "input", "params": {}})
        self.fake.answer = lambda command, input: Done(1, stderr="Error: Shortcuts is not allowed")
        self.plugin.handle({"type": "lookup", "request": 7, "condition": "answers_yes", "param": "name", "params": {}})
        self.assertEqual([(message["request"], message["ok"]) for message in self.results()], [(6, False), (7, False)])
        self.assertIn("could not be listed", self.results()[1]["error"])


class ProtocolTests(PluginTest):
    def test_ping_unknown_action_and_unknown_condition(self):
        self.plugin.handle({"type": "ping"})
        self.plugin.handle({"type": "invoke", "request": 3, "action": "other", "params": {}})
        self.plugin.handle({"type": "check", "request": 4, "condition": "other", "params": {}})
        self.assertEqual(self.sent[0], {"type": "pong"})
        self.assertEqual([message["ok"] for message in self.results()], [False, False])

    def test_the_manifest_matches_the_code(self):
        with open(os.path.join(plugin.HERE, "plugin.json"), encoding="utf-8") as file:
            manifest = __import__("json").load(file)
        self.assertEqual(manifest["permissions"]["variables"], [plugin.OUTPUT_VARIABLE])
        self.assertEqual([action["id"] for action in manifest["actions"]], ["run"])
        self.assertEqual([condition["id"] for condition in manifest["conditions"]], ["answers_yes"])


@unittest.skipUnless(os.path.exists(plugin.OSASCRIPT), "drawing needs macOS")
class RenderTests(unittest.TestCase):
    def test_render_draws_every_face(self):
        with tempfile.TemporaryDirectory() as folder:
            artist = plugin.Artist(folder)
            for state in ("ready", "running", "done", "failed", "missing", "error"):
                for dial in (False, True):
                    _, image = artist.image(plugin.Face("A long shortcut name that is cut", state, state), dial)
                    self.assertTrue(base64.b64decode(image).startswith(b"\x89PNG"))


if __name__ == "__main__":
    unittest.main()
