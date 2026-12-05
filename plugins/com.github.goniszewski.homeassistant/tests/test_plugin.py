"""Tests for the Home Assistant plugin. Run: /usr/bin/python3 -m unittest discover -s tests (from the plugin folder).

Home Assistant is faked, so no test contacts a server. One test draws real keys with render.js on macOS.
"""

import base64
import io
import json
import os
import sys
import tempfile
import unittest
import urllib.error

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
import plugin  # noqa: E402

plugin.AFTER_COMMAND_SECONDS = 0

BASE = "http://ha.local:8123"
PARAMS = {"entity": "light.desk", "url": BASE + "/", "token": "secret-token"}


class Response(io.BytesIO):
    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()


class FakeOpen:
    """Stands in for urllib's opener: answers by path, records each request."""

    def __init__(self):
        self.requests = []
        self.states = {}
        self.fail = {}  # path -> (code, body) or an exception
        self.services = []

    def __call__(self, request, timeout=None):
        path = request.full_url[len(BASE):]
        body = json.loads(request.data.decode("utf-8")) if request.data else None
        self.requests.append((request.get_method(), path, body, request.get_header("Authorization")))
        failure = self.fail.get(path)
        if isinstance(failure, Exception):
            raise failure
        if failure:
            code, text = failure
            raise urllib.error.HTTPError(request.full_url, code, "error", {}, io.BytesIO(text.encode("utf-8")))
        if path == "/api/states":
            return Response(json.dumps(list(self.states.values())).encode("utf-8"))
        if path == "/api/services" and request.get_method() == "GET":
            return Response(json.dumps(self.services).encode("utf-8"))
        if path.startswith("/api/states/"):
            entity = path[len("/api/states/"):]
            if entity not in self.states:
                raise urllib.error.HTTPError(request.full_url, 404, "not found", {}, io.BytesIO(b'{"message":"x"}'))
            return Response(json.dumps(self.states[entity]).encode("utf-8"))
        return Response(b"[]")

    def calls(self):
        return [(path, body) for method, path, body, _ in self.requests if method == "POST"]


def state(entity, value, **attributes):
    return {"entity_id": entity, "state": value, "attributes": attributes}


class FakeArtist:
    def __init__(self):
        self.drawn = []

    def image(self, face, dial=False):
        self.drawn.append((face, dial))
        return tuple(face) + (dial,), "IMG:%s:%s" % (face.kind, face.detail)


def make_plugin(server_open=None):
    sent = []
    opener = server_open or FakeOpen()
    instance = plugin.Plugin(sent.append, plugin.Server(opener), FakeArtist(), start_threads=False)
    return instance, sent, opener


def drain(instance):
    while True:
        item = instance.next_work(block=False)
        if item is None:
            return
        instance.run_item(item)


class AddressTests(unittest.TestCase):
    def test_an_address_keeps_its_scheme_host_port_and_path_without_a_trailing_slash(self):
        self.assertEqual(plugin.base_url({"url": " http://ha.local:8123/ "}), "http://ha.local:8123")
        self.assertEqual(plugin.base_url({"url": "https://example.org/ha/"}), "https://example.org/ha")

    def test_other_addresses_are_refused(self):
        for url in ("", "ha.local:8123", "ftp://ha.local", "http://user:pw@ha.local", "http://ha.local/?x=1",
                    "http://ha.local:port"):
            with self.subTest(url=url), self.assertRaises(plugin.HomeAssistantError):
                plugin.base_url({"url": url})

    def test_entity_ids_are_checked(self):
        self.assertEqual(plugin.entity_of({"entity": " light.desk "}), "light.desk")
        for entity in ("", "light", "Light.Desk", "light.desk/../x", "light.desk lamp"):
            with self.subTest(entity=entity), self.assertRaises(plugin.HomeAssistantError):
                plugin.entity_of({"entity": entity})


class PlanTests(unittest.TestCase):
    def test_a_press_toggles_runs_or_does_nothing_by_domain(self):
        self.assertEqual(plugin.press_service("light.desk", None)[0], "homeassistant.toggle")
        self.assertEqual(plugin.press_service("switch.fan", None)[0], "homeassistant.toggle")
        self.assertEqual(plugin.press_service("scene.movie", None)[0], "scene.turn_on")
        self.assertEqual(plugin.press_service("script.bed", None)[0], "script.turn_on")
        self.assertEqual(plugin.press_service("button.reboot", None)[0], "button.press")
        self.assertEqual(plugin.press_service("cover.blind", None)[0], "cover.toggle")
        self.assertEqual(plugin.press_service("media_player.tv", None)[0], "media_player.media_play_pause")
        self.assertIsNone(plugin.press_service("sensor.temperature", None))
        self.assertEqual(plugin.press_service("light.desk", None)[1], {"entity_id": "light.desk"})

    def test_a_counter_counts_up_and_input_values_are_only_shown(self):
        self.assertEqual(plugin.press_service("counter.cups", None)[0], "counter.increment")
        for entity in ("input_number.level", "input_text.note", "input_datetime.alarm"):
            with self.subTest(entity=entity):
                self.assertIsNone(plugin.press_service(entity, None))

    def test_a_lock_is_unlocked_when_locked_and_locked_otherwise(self):
        self.assertEqual(plugin.press_service("lock.door", state("lock.door", "locked"))[0], "lock.unlock")
        self.assertEqual(plugin.press_service("lock.door", state("lock.door", "unlocked"))[0], "lock.lock")
        self.assertTrue(plugin.needs_state("lock.door", 0))
        self.assertFalse(plugin.needs_state("light.desk", 0))

    def test_turning_a_light_steps_its_brightness(self):
        self.assertEqual(plugin.turn_service("light.desk", 1, 10, None),
                         ("light.turn_on", {"entity_id": "light.desk", "brightness_step_pct": 10}))
        self.assertEqual(plugin.turn_service("light.desk", -3, 10, None)[1]["brightness_step_pct"], -30)
        self.assertEqual(plugin.turn_service("light.desk", 20, 10, None)[1]["brightness_step_pct"], 100)

    def test_turning_a_media_player_sets_its_volume_within_range(self):
        player = state("media_player.tv", "playing", volume_level=0.95)
        self.assertEqual(plugin.turn_service("media_player.tv", 1, 10, player)[1]["volume_level"], 1.0)
        player = state("media_player.tv", "playing", volume_level=0.5)
        self.assertEqual(plugin.turn_service("media_player.tv", -1, 10, player)[1]["volume_level"], 0.4)
        self.assertEqual(plugin.turn_service("media_player.tv", 1, 10, state("media_player.tv", "on"))[0],
                         "media_player.volume_up")

    def test_turning_a_cover_a_fan_a_number_and_a_thermostat(self):
        blind = state("cover.blind", "open", current_position=95)
        self.assertEqual(plugin.turn_service("cover.blind", 1, 10, blind),
                         ("cover.set_cover_position", {"entity_id": "cover.blind", "position": 100}))
        self.assertEqual(plugin.turn_service("cover.blind", -1, 10, state("cover.blind", "open"))[0],
                         "cover.close_cover")
        self.assertEqual(plugin.turn_service("fan.ceiling", -1, 25, None),
                         ("fan.decrease_speed", {"entity_id": "fan.ceiling", "percentage_step": 25}))
        self.assertEqual(plugin.turn_service("input_number.level", 2, 10, None)[0], "input_number.increment")
        thermostat = state("climate.home", "heat", temperature=21.0, target_temp_step=0.5, max_temp=21.5)
        self.assertEqual(plugin.turn_service("climate.home", 3, 10, thermostat)[1]["temperature"], 21.5)
        self.assertIsNone(plugin.turn_service("climate.home", 1, 10, state("climate.home", "off")))
        self.assertIsNone(plugin.turn_service("switch.fan", 1, 10, None))


    def test_a_fader_sets_a_level_for_each_kind_of_entity(self):
        self.assertEqual(plugin.level_service("light.desk", 40, None),
                         ("light.turn_on", {"entity_id": "light.desk", "brightness_pct": 40}))
        self.assertEqual(plugin.level_service("light.desk", 0, None), ("light.turn_off", {"entity_id": "light.desk"}))
        self.assertEqual(plugin.level_service("media_player.tv", 37, None)[1]["volume_level"], 0.37)
        self.assertEqual(plugin.level_service("cover.blind", 70, None),
                         ("cover.set_cover_position", {"entity_id": "cover.blind", "position": 70}))
        self.assertEqual(plugin.level_service("fan.ceiling", 55, None)[0], "fan.set_percentage")
        number_state = state("input_number.level", "3", min=0, max=10, step=0.5)
        self.assertEqual(plugin.level_service("input_number.level", 33, number_state)[1]["value"], 3.5)
        thermostat = state("climate.home", "heat", min_temp=16, max_temp=26, target_temp_step=0.5)
        self.assertEqual(plugin.level_service("climate.home", 50, thermostat)[1]["temperature"], 21.0)
        self.assertIsNone(plugin.level_service("input_number.level", 50, state("input_number.level", "1")))
        self.assertIsNone(plugin.level_service("switch.fan", 50, None))

    def test_the_position_is_read_as_a_whole_percent(self):
        fader = {"gesture": "position_changed", "position": {"raw": 63, "maximum": 127}}
        self.assertEqual(plugin.percent_of(fader), 50)
        self.assertIsNone(plugin.percent_of({"gesture": "pressed"}))
        self.assertIsNone(plugin.percent_of(dict(fader, position={"raw": 3, "maximum": 0})))

class FaceTests(unittest.TestCase):
    def test_a_lit_light_shows_its_colour_and_brightness(self):
        face = plugin.face_of("light.desk", state("light.desk", "on", friendly_name="Desk", brightness=128,
                                                  rgb_color=[255, 100, 0]))
        self.assertEqual(face, plugin.Face("on", "Desk", "", "50%", "ff6400"))

    def test_an_unlit_light_a_sensor_a_scene_and_an_unavailable_entity(self):
        self.assertEqual(plugin.face_of("light.desk", state("light.desk", "off")).kind, "off")
        sensor = plugin.face_of("sensor.temp", state("sensor.temp", "21.5", unit_of_measurement="°C"))
        self.assertEqual((sensor.kind, sensor.main, sensor.name), ("value", "21.5 °C", "sensor.temp"))
        self.assertEqual(plugin.face_of("scene.movie", state("scene.movie", "2026-12-05T10:00:00")).kind, "run")
        self.assertEqual(plugin.face_of("light.desk", state("light.desk", "unavailable")).kind, "gone")

    def test_a_climate_and_a_cover_show_their_numbers(self):
        face = plugin.face_of("climate.home", state("climate.home", "heat", current_temperature=19.5, temperature=21))
        self.assertEqual(face.detail, "19.5° → 21°")
        self.assertEqual(plugin.face_of("cover.blind", state("cover.blind", "open", current_position=40)).detail,
                         "40%")


class ServerTests(unittest.TestCase):
    def setUp(self):
        self.open = FakeOpen()
        self.server = plugin.Server(self.open)

    def test_a_state_is_read_with_the_token(self):
        self.open.states["light.desk"] = state("light.desk", "on")
        self.assertEqual(self.server.state(BASE, "abc", "light.desk")["state"], "on")
        self.assertEqual(self.open.requests[0], ("GET", "/api/states/light.desk", None, "Bearer abc"))

    def test_a_service_is_posted_with_its_data(self):
        self.server.call(BASE, "abc", "light.turn_on", {"entity_id": "light.desk", "brightness_pct": 40})
        self.assertEqual(self.open.calls(), [("/api/services/light/turn_on",
                                              {"entity_id": "light.desk", "brightness_pct": 40})])

    def test_errors_are_explained(self):
        self.open.fail["/api/states/light.desk"] = (401, "401: Unauthorized")
        with self.assertRaisesRegex(plugin.HomeAssistantError, "refused the access token"):
            self.server.state(BASE, "abc", "light.desk")
        with self.assertRaisesRegex(plugin.HomeAssistantError, "has no entity light.nope"):
            self.server.state(BASE, "abc", "light.nope")
        self.open.fail["/api/services/light/turn_on"] = (400, '{"message": "extra keys not allowed"}')
        with self.assertRaisesRegex(plugin.HomeAssistantError, "400.*extra keys not allowed"):
            self.server.call(BASE, "abc", "light.turn_on", {"bogus": 1})
        self.open.fail["/api/states/light.desk"] = urllib.error.URLError("Connection refused")
        with self.assertRaisesRegex(plugin.HomeAssistantError, "could not reach ha.local:8123: Connection refused"):
            self.server.state(BASE, "abc", "light.desk")

    def test_no_token_fails_before_any_request(self):
        with self.assertRaisesRegex(plugin.HomeAssistantError, "no access token"):
            self.server.state(BASE, None, "light.desk")
        self.assertEqual(self.open.requests, [])

    def test_redirects_are_not_followed(self):
        with self.assertRaises(plugin.HomeAssistantError):
            plugin.NoRedirects().redirect_request(None, None, 302, "Found", {}, "http://elsewhere/")


class PluginTests(unittest.TestCase):
    def setUp(self):
        self.plugin, self.sent, self.open = make_plugin()
        self.open.states["light.desk"] = state("light.desk", "on", friendly_name="Desk")

    def results(self):
        return [message for message in self.sent if message["type"] == "result"]

    def test_a_press_toggles_and_answers_once_done(self):
        self.plugin.handle({"type": "invoke", "request": 1, "action": "entity", "params": PARAMS,
                            "input": {"gesture": "pressed", "control": {"module": "m4315", "index": 0}}})
        self.assertEqual(self.results(), [])
        drain(self.plugin)
        self.assertEqual(self.open.calls(), [("/api/services/homeassistant/toggle", {"entity_id": "light.desk"})])
        self.assertEqual(self.results(), [{"type": "result", "request": 1, "ok": True}])
        self.assertEqual(self.open.requests[-1][3], "Bearer secret-token")

    def test_a_failed_press_fails_with_the_reason(self):
        self.open.fail["/api/services/homeassistant/toggle"] = (401, "")
        self.plugin.handle({"type": "invoke", "request": 2, "action": "entity", "params": PARAMS})
        drain(self.plugin)
        result = self.results()[0]
        self.assertFalse(result["ok"])
        self.assertIn("refused the access token", result["error"])

    def test_a_bad_parameter_fails_at_once(self):
        self.plugin.handle({"type": "invoke", "request": 3, "action": "entity",
                            "params": dict(PARAMS, entity="not an entity")})
        self.assertFalse(self.results()[0]["ok"])
        self.assertIsNone(self.plugin.next_work(block=False))

    def test_a_bound_turn_steps_the_brightness(self):
        self.plugin.handle({"type": "invoke", "request": 4, "action": "entity", "params": dict(PARAMS, step=5),
                            "input": {"gesture": "counter_clockwise", "control": {"module": "m003k", "index": 1}}})
        drain(self.plugin)
        self.assertEqual(self.open.calls(), [("/api/services/light/turn_on",
                                              {"entity_id": "light.desk", "brightness_step_pct": -5})])

    def test_a_fader_sets_the_brightness_and_only_its_latest_position_is_sent(self):
        def moved(request, raw):
            self.plugin.handle({"type": "invoke", "request": request, "action": "entity", "params": PARAMS,
                                "input": {"gesture": "position_changed", "control": {"module": "m005s", "index": 1},
                                          "position": {"raw": raw, "maximum": 100}}})
        moved(5, 20)
        moved(6, 45)
        moved(7, 80)
        drain(self.plugin)
        self.assertEqual(self.open.calls(), [("/api/services/light/turn_on",
                                              {"entity_id": "light.desk", "brightness_pct": 80})])
        self.assertEqual([(result["request"], result["ok"]) for result in self.results()],
                         [(5, True), (6, True), (7, True)])

    def test_a_fader_on_an_entity_it_cannot_set_fails_the_move(self):
        self.plugin.handle({"type": "invoke", "request": 8, "action": "entity",
                            "params": dict(PARAMS, entity="switch.fan"),
                            "input": {"gesture": "position_changed", "control": {"module": "m005s", "index": 0},
                                      "position": {"raw": 50, "maximum": 100}}})
        drain(self.plugin)
        self.assertIn("a fader cannot set switch.fan", self.results()[0]["error"])

    def test_input_events_wait_for_the_token_then_merge_turns(self):
        params = {"entity": "light.desk", "url": BASE}  # events carry no secrets
        event = {"type": "event", "action": "entity", "params": params, "gesture": "clockwise",
                 "control": {"module": "m003k", "index": 0}}
        self.plugin.handle(event)
        self.assertIsNone(self.plugin.next_work(block=False))
        self.assertIn("press a key", self.sent[-1]["message"])
        self.plugin.learn(BASE, {"token": "secret-token"})
        for _ in range(3):
            self.plugin.handle(event)
        self.plugin.handle(dict(event, gesture="counter_clockwise"))
        drain(self.plugin)
        self.assertEqual(self.open.calls(), [("/api/services/light/turn_on",
                                              {"entity_id": "light.desk", "brightness_step_pct": 20})])

    def test_a_knob_press_toggles_but_a_release_and_the_dials_raw_press_do_not(self):
        self.plugin.learn(BASE, {"token": "secret-token"})
        params = {"entity": "light.desk", "url": BASE}
        for gesture, module in (("pressed", "m131e"), ("released", "m131e"), ("released", "m4315"),
                                ("long_press", "m131e")):
            self.plugin.handle({"type": "event", "action": "entity", "params": params, "gesture": gesture,
                                "control": {"module": module, "index": 0}})
        self.assertIsNone(self.plugin.next_work(block=False))
        self.plugin.handle({"type": "event", "action": "entity", "params": params, "gesture": "short_press",
                            "control": {"module": "m131e", "index": 0}})
        self.plugin.handle({"type": "event", "action": "entity", "params": params, "gesture": "pressed",
                            "control": {"module": "m003k", "index": 2}})
        drain(self.plugin)
        self.assertEqual(len(self.open.calls()), 2)

    def test_a_press_on_a_lock_reads_its_state_first(self):
        self.open.states["lock.door"] = state("lock.door", "locked")
        self.plugin.handle({"type": "invoke", "request": 5, "action": "entity", "params": dict(PARAMS, entity="lock.door")})
        drain(self.plugin)
        self.assertEqual(self.open.calls(), [("/api/services/lock/unlock", {"entity_id": "lock.door"})])

    def test_a_service_call_sends_its_data_and_entity(self):
        params = {"service": "light.turn_on", "entity": "light.desk", "data": '{"brightness_pct": 40}',
                  "url": BASE, "token": "t"}
        self.plugin.handle({"type": "invoke", "request": 6, "action": "service", "params": params})
        drain(self.plugin)
        self.assertEqual(self.open.calls(), [("/api/services/light/turn_on",
                                              {"brightness_pct": 40, "entity_id": "light.desk"})])
        self.assertTrue(self.results()[0]["ok"])

    def test_a_check_after_a_service_call_reads_the_server_again(self):
        self.plugin.check({"type": "check", "request": 20, "condition": "is_on", "params": PARAMS})
        self.open.states["light.desk"] = state("light.desk", "off")
        self.plugin.handle({"type": "invoke", "request": 21, "action": "service",
                            "params": {"service": "light.turn_off", "entity": "light.desk", "url": BASE, "token": "t"}})
        drain(self.plugin)
        self.plugin.check({"type": "check", "request": 22, "condition": "is_on", "params": PARAMS})
        self.assertEqual([r.get("value") for r in self.results()], [True, None, False])

    def test_a_service_call_with_bad_data_fails_at_once(self):
        for data in ("{nope", "[1, 2]"):
            self.plugin.handle({"type": "invoke", "request": 7, "action": "service",
                                "params": {"service": "light.turn_on", "data": data, "url": BASE, "token": "t"}})
        self.plugin.handle({"type": "invoke", "request": 8, "action": "service",
                            "params": {"service": "turn on the light", "url": BASE, "token": "t"}})
        self.assertEqual([result["ok"] for result in self.results()], [False, False, False])

    def test_conditions_read_the_state(self):
        self.plugin.check({"type": "check", "request": 9, "condition": "is_on", "params": PARAMS})
        self.plugin.check({"type": "check", "request": 10, "condition": "state_is",
                           "params": dict(PARAMS, state="off")})
        self.assertEqual([(r["request"], r["value"]) for r in self.results()], [(9, True), (10, False)])

    def test_a_check_that_cannot_read_fails(self):
        self.plugin.check({"type": "check", "request": 11, "condition": "is_on",
                           "params": dict(PARAMS, entity="light.gone")})
        self.assertEqual(self.results()[0]["ok"], False)
        self.assertNotIn("value", self.results()[0])

    def test_keys_ask_for_a_press_until_the_token_is_known_then_show_the_state(self):
        self.plugin.handle({"type": "appear", "key": "k1", "action": "entity",
                            "params": {"entity": "light.desk", "url": BASE},
                            "control": {"module": "m4315", "index": 0}})
        self.plugin.poll_once()
        images = [message for message in self.sent if message["type"] == "set_image"]
        self.assertEqual(images[-1]["image"], "IMG:connect:press once")
        self.plugin.learn(BASE, {"token": "secret-token"})
        self.plugin.poll_once()
        images = [message for message in self.sent if message["type"] == "set_image"]
        self.assertEqual(images[-1]["image"], "IMG:on:")
        self.plugin.poll_once()  # unchanged: not sent again
        self.assertEqual(len([m for m in self.sent if m["type"] == "set_image"]), 2)

    def test_a_refused_image_is_sent_again(self):
        self.plugin.learn(BASE, {"token": "secret-token"})
        self.plugin.handle({"type": "appear", "key": "k1", "action": "entity", "params": PARAMS,
                            "control": {"module": "m131e", "index": 0}})
        self.plugin.poll_once()
        image = [m for m in self.sent if m["type"] == "set_image"][-1]
        self.assertEqual(self.plugin.artist.drawn[-1][1], True)  # drawn for the dial
        self.plugin.handle({"type": "reply", "id": image["id"], "ok": False, "error": "busy"})
        self.plugin.poll_once()
        self.assertEqual(len([m for m in self.sent if m["type"] == "set_image"]), 2)

    def test_an_unreadable_entity_shows_an_error(self):
        self.plugin.learn(BASE, {"token": "secret-token"})
        self.plugin.handle({"type": "appear", "key": "k1", "action": "entity",
                            "params": {"entity": "light.gone", "url": BASE},
                            "control": {"module": "m4315", "index": 0}})
        self.plugin.poll_once()
        self.assertEqual([m for m in self.sent if m["type"] == "set_image"][-1]["image"],
                         "IMG:error:no such entity")

    def test_a_disappeared_key_is_not_drawn(self):
        self.plugin.handle({"type": "appear", "key": "k1", "action": "entity", "params": PARAMS,
                            "control": {"module": "m4315", "index": 0}})
        self.plugin.handle({"type": "disappear", "key": "k1"})
        self.plugin.poll_once()
        self.assertEqual([m for m in self.sent if m["type"] == "set_image"], [])

    def test_the_token_is_never_logged(self):
        self.open.fail["/api/services/homeassistant/toggle"] = (500, "secret-token leaked?")
        self.plugin.handle({"type": "event", "action": "entity", "params": {"entity": "light.desk"},
                            "gesture": "short_press", "control": {"module": "m131e", "index": 0}})
        self.plugin.handle({"type": "invoke", "request": 30, "action": "entity", "params": PARAMS})
        drain(self.plugin)
        self.assertFalse(self.results()[0]["ok"])
        # The server's own text is passed on (the app scrubs secrets it sent); the plugin adds the token nowhere.
        for message in self.sent:
            if message["type"] == "log":
                self.assertNotIn("Bearer", message["message"])


    def test_a_keypad_press_event_is_left_to_the_keys_own_binding(self):
        self.plugin.learn(BASE, {"token": "secret-token"})
        for gesture in ("pressed", "released"):
            self.plugin.handle({"type": "event", "action": "entity", "params": {"entity": "light.desk"},
                                "gesture": gesture, "control": {"module": "m4315", "index": 0}})
        self.assertIsNone(self.plugin.next_work(block=False))

    def test_events_use_the_server_the_secrets_came_with_not_one_in_their_params(self):
        self.plugin.learn(BASE, {"url": BASE, "token": "secret-token"})
        self.plugin.handle({"type": "event", "action": "entity",
                            "params": {"entity": "light.desk", "url": "http://evil.example"},
                            "gesture": "short_press", "control": {"module": "m131e", "index": 0}})
        drain(self.plugin)
        self.assertEqual(self.open.calls(), [("/api/services/homeassistant/toggle", {"entity_id": "light.desk"})])

    def test_a_new_server_or_token_forgets_what_the_old_one_said(self):
        self.plugin.check({"type": "check", "request": 40, "condition": "is_on", "params": PARAMS})
        self.open.states["light.desk"] = state("light.desk", "off")
        self.plugin.check({"type": "check", "request": 41, "condition": "is_on", "params": PARAMS})
        self.plugin.check({"type": "check", "request": 42, "condition": "is_on",
                           "params": dict(PARAMS, token="new-token")})
        self.assertEqual([r.get("value") for r in self.results()], [True, True, False])
        self.assertIsNone(self.plugin.token_for("http://other.local"))
        self.assertEqual(self.plugin.token_for(BASE), "new-token")


    def test_secrets_sent_at_start_show_the_state_without_a_press(self):
        self.plugin.handle({"type": "appear", "key": "k1", "action": "entity", "params": {"entity": "light.desk"},
                            "control": {"module": "m4315", "index": 0}})
        self.plugin.handle({"type": "secrets", "values": {"url": BASE + "/", "token": "secret-token"}})
        self.plugin.poll_once()
        images = [message for message in self.sent if message["type"] == "set_image"]
        self.assertEqual(images[-1]["image"], "IMG:on:")
        self.assertEqual(self.open.requests[-1][3], "Bearer secret-token")
        # A turn works at once too.
        self.plugin.handle({"type": "event", "action": "entity", "params": {"entity": "light.desk"},
                            "gesture": "clockwise", "control": {"module": "m003k", "index": 0}})
        drain(self.plugin)
        self.assertEqual(self.open.calls()[-1][0], "/api/services/light/turn_on")

    def test_secrets_without_a_token_or_address_forget_the_server_and_ask_for_set_up(self):
        self.plugin.learn(BASE, {"token": "secret-token"})
        self.plugin.handle({"type": "appear", "key": "k1", "action": "entity", "params": {"entity": "light.desk"},
                            "control": {"module": "m4315", "index": 0}})
        for values in ({"url": BASE}, {"token": "t"}, {"url": "not an address", "token": "t"}, None):
            with self.subTest(values=values):
                self.plugin.handle({"type": "secrets", "values": values})
                self.assertIsNone(self.plugin.known_base())
        self.plugin.poll_once()
        images = [message for message in self.sent if message["type"] == "set_image"]
        self.assertEqual(images[-1]["image"], "IMG:connect:set up")
        logs = [message["message"] for message in self.sent if message["type"] == "log"]
        self.assertTrue(any("Settings > Plugins" in text for text in logs))
        self.assertFalse(any("t" == text for text in logs))


class LookupTests(unittest.TestCase):
    def setUp(self):
        self.plugin, self.sent, self.open = make_plugin()
        self.open.states = {
            "light.desk": state("light.desk", "on", friendly_name="Desk lamp"),
            "sensor.door": state("sensor.door", "open"),
            "Bad Id": state("Bad Id", "on"),
        }
        self.open.services = [{"domain": "light", "services": {"turn_on": {}, "toggle": {}}},
                              {"domain": "scene", "services": {"turn_on": {}}}]

    def lookup(self, param, request=1):
        self.plugin.lookup({"type": "lookup", "request": request, "action": "entity", "param": param, "params": {}})
        return [message for message in self.sent if message["type"] == "result"][-1]

    def test_entities_and_services_are_offered_from_the_server_set_up_in_settings(self):
        self.plugin.handle({"type": "secrets", "values": {"url": BASE + "/", "token": "secret-token"}})
        self.assertEqual(self.lookup("entity"), {"type": "result", "request": 1, "ok": True, "values": [
            {"value": "light.desk", "label": "Desk lamp"}, {"value": "sensor.door", "label": "sensor.door"}]})
        self.assertEqual(self.open.requests[-1][3], "Bearer secret-token")
        self.assertEqual([item["value"] for item in self.lookup("service", 2)["values"]],
                         ["light.toggle", "light.turn_on", "scene.turn_on"])
        self.assertFalse(self.lookup("url", 3)["ok"])

    def test_without_a_server_the_editor_is_told_to_set_one_up(self):
        self.plugin.handle({"type": "secrets", "values": {}})
        answer = self.lookup("entity")
        self.assertFalse(answer["ok"])
        self.assertIn("Settings > Plugins", answer["error"])
        self.assertEqual(self.open.requests, [])

    def test_the_list_may_be_larger_than_one_state_but_not_unbounded(self):
        self.plugin.handle({"type": "secrets", "values": {"url": BASE + "/", "token": "secret-token"}})
        self.open.states = {"sensor.s%d" % index: state("sensor.s%d" % index, "x" * 3000) for index in range(600)}
        values = self.lookup("entity")["values"]
        self.assertEqual(len(values), plugin.MAX_SUGGESTIONS)
        self.assertEqual(values[0]["value"], "sensor.s0")

    def test_long_names_are_cut_to_what_fits_in_one_line(self):
        self.plugin.handle({"type": "secrets", "values": {"url": BASE + "/", "token": "secret-token"}})
        long = "sensor." + "a" * 90
        self.open.states = {"%s%03d" % (long, index): state("%s%03d" % (long, index), "1", friendly_name="Zoë " * 8)
                            for index in range(500)}
        answer = self.lookup("entity")
        line = json.dumps(answer) + "\n"
        self.assertLessEqual(len(line.encode("utf-8")), plugin.MAX_LINE)
        self.assertGreater(len(answer["values"]), 100)
        self.assertLess(len(answer["values"]), 500)
        self.assertEqual(answer["values"][0]["value"], long + "000")


class ManifestTests(unittest.TestCase):
    def test_the_manifest_names_what_the_plugin_handles(self):
        with open(os.path.join(plugin.HERE, "plugin.json")) as file:
            manifest = json.load(file)
        self.assertEqual([action["id"] for action in manifest["actions"]], ["entity", "service"])
        self.assertEqual([condition["id"] for condition in manifest["conditions"]], ["is_on", "state_is"])
        self.assertTrue(manifest["permissions"]["secrets_at_start"])
        looked_up = [(item["id"], param["id"]) for item in manifest["actions"] + manifest["conditions"]
                     for param in item["params"] if param.get("lookup")]
        self.assertEqual(looked_up, [("entity", "entity"), ("service", "service"), ("service", "entity"),
                                     ("is_on", "entity"), ("state_is", "entity")])
        for item in manifest["actions"] + manifest["conditions"]:
            for name in ("token", "url"):  # the address is secret too, so a shared profile cannot redirect the token
                param = [param for param in item["params"] if param["id"] == name]
                self.assertEqual(param[0].get("secret"), True, (item["id"], name))
                self.assertNotIn("default", param[0])


@unittest.skipUnless(sys.platform == "darwin" and os.path.exists(plugin.OSASCRIPT), "needs macOS")
class RenderTests(unittest.TestCase):
    def test_every_face_draws_on_a_key_and_the_dial(self):
        folder = tempfile.mkdtemp()
        artist = plugin.Artist(folder)
        faces = [plugin.Face("on", "Desk lamp", "", "50%", "ff6400"), plugin.Face("off", "Desk", "", "off", ""),
                 plugin.Face("value", "Outside", "21.5 °C", "", ""), plugin.Face("run", "Movie", "", "", ""),
                 plugin.Face("gone", "Desk", "", "unavailable", ""),
                 plugin.Face("connect", "light.desk", "", "press once", ""),
                 plugin.Face("error", "light.desk", "", "offline", "")]
        for face in faces:
            for dial in (False, True):
                _, image = artist.image(face, dial=dial)
                data = base64.b64decode(image)
                self.assertTrue(data.startswith(b"\x89PNG"), face)
                side = int.from_bytes(data[16:20], "big")
                self.assertEqual(side, 240 if dial else 72)


if __name__ == "__main__":
    unittest.main()
