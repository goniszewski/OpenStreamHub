# Writing a plugin

Status (17 November 2026): **manifest schema 1**, with the first-enable dialog and Keychain secrets ([design](plugins-design.md), step 5), input events (step 4a), plugin conditions (step 4b), key images (step 4c) and dial images, and installing from Settings (step 6a). Schema 1 is stable: a change that would make an older app misread a manifest gets a new schema number. Built on macOS only.

A plugin adds actions a key can run, such as switching smart lights, conditions an if / else can test, such as whether a light is on, and pictures on the keys that run its actions. It is a separate program that the OpenStreamHub app starts and talks to over a local socket. It can be written in any language. A working example in Python, using only the standard library, is in [`examples/plugins/com.example.notify`](../examples/plugins/com.example.notify). For a plugin meant for use rather than learning, see the official [Now Playing](../plugins/com.github.goniszewski.nowplaying) plugin: one key for Apple Music or Spotify that tells a short, long and double press apart from input events, and draws the cover on the key, [Claude Code](../plugins/com.github.goniszewski.claudecode), which reads state that hooks of another program write to its data folder, and [Home Assistant](../plugins/com.github.goniszewski.homeassistant), which talks to a server with a token kept as a secret.

**A plugin runs as you.** It can do anything you could do. The permissions a manifest lists are shown to the user but nothing enforces them, apart from the variables it may set.

## Enabling

A plugin does not run until you enable it. In Settings > Plugins a plugin shows **Enable…**, which opens a dialog listing what its manifest declares: name, id, version, folder, the program and arguments it starts, its actions and conditions with their parameters, its permissions and the secrets it uses, naming those already stored, which it will be sent. **Enable** approves exactly that `plugin.json`: the app keeps its SHA-256 in `plugin-approvals.json` in the app data folder (outside the plugins folder). If the file changed while the dialog was open, nothing is enabled, the dialog closes with the reason, and you review it again. A damaged approvals file enables nothing; it is kept as `plugin-approvals.json.damaged` at the next change.

Any change to `plugin.json`, even a space, needs a new approval: the plugin shows that its manifest changed and **Review…**, and it does not start until you enable it again. An update to the plugin's program alone does not. **Disable** removes the approval and stops the plugin at once.

A plugin that is not enabled is not a failure: it is not restarted, and a press on it fails at once with "not enabled: enable it in Settings > Plugins". Enabling it while a Live profile uses it starts it at once.

## Secrets

A text parameter with `"secret": true`, such as an access token, is never saved in a profile. Its value is kept in the macOS Keychain, one item per plugin id and parameter id (account `plugin-secret:<plugin id>:<param id>`), shared by every key, action and condition of that plugin with a secret of that id. Set, change or forget it in Settings > Plugins; the value is never shown again. Settings and the editor show only whether it is set, which the app asks the Keychain without reading the value (or that the Keychain could not tell).

An export leaves out every value of a parameter that the installed manifest marks secret, in plugin actions and plugin conditions, and says which it left out. A plugin that is not installed when you export cannot be checked, so a value saved for one of its parameters stays in the file.

When a key is pressed, the app reads the value (the first time only; a read that fails is reported for a minute before the Keychain is asked again) and adds it to the parameters sent to the plugin. A required secret that is not set fails the press at once. Where the plugin's log, stderr or error texts contain a secret value the app has sent it this session (also one changed or forgotten since, up to 16 per plugin) or holds for it now, it is kept as `[secret]`, so a plugin that echoes one does not leak it into Settings or the activity log. This is a safety net, not a guarantee; the plugin chooses what it prints:

- Only values the app has sent the plugin or read in this session are known, so a secret no press has used yet is not taken out.
- Values shorter than 4 bytes are not taken out, since they would match ordinary text.
- A stderr line longer than 64 KiB is cut before it is checked, so a value split by the cut can remain.
- Values a plugin writes with `set_variable` are not checked.

**Secrets at start.** By default a plugin gets its secrets only with a press or a check, so a plugin that shows live state on its keys (such as Home Assistant) cannot reach its server until the first press. A manifest with `"permissions": {"secrets_at_start": true}` is instead sent a `secrets` message after `welcome`, holding each of its stored secrets that is set (by parameter id, each once), and the whole set again whenever one is set or forgotten in Settings > Plugins; one that is no longer set is missing from it. The values are read on a thread of the app's own, so a Keychain prompt does not hold up the plugin's other messages; a value that cannot be read is left out, and the next press reports why. Values sent this way are taken out of the plugin's logs like those sent with a press. Presses and checks still carry the secrets as before. The first-enable dialog names the permission, and an older app ignores it, so the plugin should still learn its secrets from presses.

A press whose secret has not been read yet waits for that read on a thread the app keeps for that plugin, without holding up presses that need no read or other plugins' presses; that plugin's presses stay in order. If its time (15 seconds, or what is left of a sequence's) runs out while it waits, for example while macOS asks whether the app may use the Keychain item, it fails and is never sent, so allowing access later does not run presses that already failed. The same holds when the module run it came from stops executing (or switches to Test) meanwhile, even if another Live run uses the plugin. With its secrets filled in, a press must still fit the text limits (2048 bytes each, 8192 for all text), or it fails without being sent. A profile saved before this change may still hold a secret's value: its presses are refused until you open the key, choose **Move to the Keychain** (or remove the value) and save. When the Keychain already holds a value, removing it from the profile is offered first, and replacing the stored value needs a second confirmation.

## Installing

In Settings > Plugins, **Install…** asks for the plugin's folder, wherever it is (such as Downloads); its name does not matter. A `.zip` is not accepted: unzip it first (Safari does by default, the Finder with a double click). The app reads the folder's `plugin.json` and shows the same review as **Enable…**, plus where the folder is, how many files it holds and how large it is, and, when the id is installed already, the version it replaces (with a warning when the new one is older) and whether its approval ends. Nothing is copied before you confirm. **Install** copies the folder and leaves the plugin not enabled, unless the copy installed now has an identical `plugin.json` and is enabled (the review says which); **Install and enable** also enables exactly the `plugin.json` shown. If `plugin.json` changed after the review opened, nothing is installed and you review it again.

The copy goes into the plugins folder, `~/Library/Application Support/<app id>/plugins/<id>/`, named by the plugin's id, through a hidden staging folder, so the plugins folder never holds half a plugin. It holds only regular files and folders: a symbolic link, a device or another special file anywhere in the folder refuses the install, naming it; so does a hard link (a file with other names, as pnpm makes in `node_modules`). `.git` and `.omc` folders (version control and coding-agent state) are skipped, at any depth; other hidden files are copied. At most 5,000 files and folders and 256 MiB. A plugin's id cannot be `plugins.sock`, and something other than a folder at `plugins/<id>` (a link, a file) refuses the install. The copy belongs to you and is not writable by other users (execute bits are kept). The folder you picked is never changed.

**Updating** is installing again: the plugin stops (presses waiting for it fail) and the app waits until its processes are gone, then the old copy is replaced whole and, if the new copy is enabled, a Live profile that uses it starts it. If its processes are not gone within 4 seconds, nothing changes and the error says to try again. An identical `plugin.json` stays enabled; any other needs enabling again (or **Install and enable**). Installing the copy that is in the plugins folder is refused. **Remove…** stops the plugin and deletes its folder, its approval, the Keychain secrets its `plugin.json` declares and its data folder; profiles that use it keep their keys, which then fail with "not installed".

**Keep state in `OSH_PLUGIN_DATA`**, never in the plugin's own folder, which an update replaces: it is `<app data>/plugin-data/<id>`, made (0700) before each start, kept across updates and deleted on remove.

**Quarantine.** A folder downloaded from the web carries macOS's quarantine flag, and the copy keeps it. An unsigned native program may then be stopped by Gatekeeper when the plugin starts, with the error shown in Settings > Plugins. Sign native programs, or use an interpreter such as `/usr/bin/python3` with a script.

Copying a folder in by hand still works: the folder's name must be the plugin's id, such as `com.example.notify`, and the folder and `plugin.json` must belong to you and must not be writable by other users (`chmod go-w`). Settings > Plugins has a button that opens the plugins folder, and lists every folder with its manifest, or the reason it cannot be used.

## When it runs

- The app starts a plugin only once it is [enabled](#enabling), and only while an **executing (Live)** module run uses it, and keeps one instance for all modules. A Test run never starts a plugin; a press there only logs what would run.
- The editor also starts it, without a Live run, to ask for suggestions for a field whose manifest says `lookup` (see [Suggestions](#suggestions)), and keeps it running a minute after the last one.
- It stops the plugin 5 seconds after the last Live run that uses it stops, so a module that restarts (a large profile change, a replug) keeps the same plugin process. On quit, every plugin stops.
- A plugin that exits, closes its connection, misses a ping or has not said hello 10 seconds after it started is restarted after 1, 2, 4, 8, 16, then 30 seconds. After 5 failures within 5 minutes it stays stopped until a profile that uses it is executed again.
- Stopping sends SIGTERM to the plugin's process group, then SIGKILL after 1 second, so helpers it started stop with it.
- The plugin starts in its folder with the app's environment plus `OSH_PLUGIN_SOCKET`, `OSH_PLUGIN_ID`, `OSH_PLUGIN_TOKEN` and `OSH_PLUGIN_DATA` (its own data folder, see [Installing](#installing)). Started from the Finder, `PATH` holds only the system folders, so name interpreters by their full path in `command`. Its stdout is discarded and its stderr is kept, with its log, in Settings > Plugins.

## Manifest: `plugin.json`

```json
{
  "schema": 1,
  "id": "com.example.lights",
  "name": "Lights",
  "version": "1.2.0",
  "command": ["/usr/bin/python3", "plugin.py"],
  "actions": [
    { "id": "toggle", "label": "Toggle a light", "events": true, "params": [
      { "id": "entity", "label": "Light", "type": "text", "variables": true, "required": true }
    ] },
    { "id": "set", "label": "Set brightness", "image": true, "params": [
      { "id": "entity", "label": "Light", "type": "text", "required": true },
      { "id": "level", "label": "Level", "type": "number", "min": 0, "max": 100, "default": 50 },
      { "id": "fade", "label": "Fade", "type": "bool" },
      { "id": "mode", "label": "Mode", "type": "choice", "choices": [{ "id": "warm", "label": "Warm" }, { "id": "cold", "label": "Cold" }] },
      { "id": "token", "label": "Access token", "type": "text", "secret": true }
    ] }
  ],
  "conditions": [
    { "id": "is_on", "label": "Light is on", "params": [
      { "id": "entity", "label": "Light", "type": "text", "variables": true, "required": true },
      { "id": "token", "label": "Access token", "type": "text", "secret": true }
    ] }
  ],
  "permissions": { "network": ["homeassistant.local:8123"], "variables": ["light_state"], "programs": false }
}
```

Unknown fields are refused, so a misspelt field is an error, not silently ignored. `schema` is read first, so a manifest of a newer schema is reported as newer, not as one with unknown fields.

| Field | Rules |
| --- | --- |
| `schema` | Required, `1`. An app refuses a schema it does not read, saying which one it reads, so a newer manifest is never misread |
| `id` | Reverse-DNS: at least two dot-separated labels of `a-z`, `0-9` and `-`, at most 128 bytes. Equal to the folder name |
| `name` | 1 to 64 bytes, one line |
| `version` | `MAJOR.MINOR.PATCH`, compared numerically |
| `command` | 1 to 16 items: the program, then its arguments, passed as they are (no shell). The program is a path inside the folder without `..`, or an absolute path |
| `actions` | Up to 64, ids unique: 1 to 64 of `a-z`, `0-9`, `_`, `-` and `.`, starting with a letter. `label` 1 to 64 bytes. May be left out, or empty, when the plugin has `conditions`: a manifest needs at least one action or condition |
| `conditions` | Optional, up to 64, ids unique among conditions (one may repeat an action's id). Each has an `id`, `label` and `params` with exactly the action rules, `secret` and `variables` included, but no `events` or `image` (see [Conditions](#conditions)) |
| `events` | Optional, `true` or `false` (the default). With `true` the plugin also hears the other input on keys and controls bound to this action (see [Input events](#input-events)) |
| `image` | Optional, `true` or `false` (the default). With `true` the plugin draws the keys that run this action and hears when they are on screen (see [Key images](#key-images)) |
| `fader` | Optional, `true` or `false` (the default). With `true` a fader may run this action: each move is an invoke whose `input` has the fader's `position` (see [Faders](#faders)). Only these actions are offered for a fader, and the app refuses a fader's invoke of any other |
| `params` | Up to 32 per action or condition, ids unique, with the variable name rules (1 to 32 of `a-z`, `0-9` and `_`, starting with a letter) |
| `type` | `text`, `number`, `bool` or `choice` |
| `required` | The press fails, and the editor shows an error, when the parameter is missing |
| `variables` | Text only: `{{name}}` references to variables the profile declares are filled in when the key is pressed |
| `secret` | Text only: the value is kept in the Keychain, never in the profile (see [Secrets](#secrets)), and logged only by length |
| `min`, `max` | Number only |
| `choices` | Choice only, required there: 1 to 64, each with an id (action id rules) and a label. The value sent is the id |
| `default` | The value the editor starts with, of the parameter's type. Not for a secret |
| `lookup` | Text only, not secret, optional. With `true` the editor asks the plugin for values to suggest in this field (see [Suggestions](#suggestions)). The field still takes any text |
| `permissions.network` | Hosts it says it connects to. Shown only |
| `permissions.variables` | Variables it may set. Enforced: `set_variable` for any other name is refused |
| `permissions.programs` | Whether it says it starts other programs. Shown only |
| `permissions.secrets_at_start` | Whether it is sent its stored secrets when it connects and when one changes, not only with a press or a check (see [Secrets](#secrets)). Needs a secret parameter. Shown in the first-enable dialog |

## Protocol

The plugin connects to `OSH_PLUGIN_SOCKET` (a Unix socket in a 0700 folder). Each message is one JSON object on one line, at most 64 KiB, in both directions. A longer line from the plugin closes the connection.

1. Within 2 seconds the plugin sends `{"type":"hello","id":"<OSH_PLUGIN_ID>","token":"<OSH_PLUGIN_TOKEN>"}`. The app answers `{"type":"welcome"}`, or `{"type":"error","error":"…"}` and closes. The token is new at every start and valid only for this plugin; a second connection is refused while one is open.
2. For each press, the app sends `{"type":"invoke","request":7,"action":"set","params":{"entity":"light.desk","level":40},"timeout_ms":15000,"input":{"gesture":"pressed","control":{"module":"m4315","index":3}}}`. Parameters with variables arrive with them filled in. `timeout_ms` is what is left of the press's time when the line is written; a press whose time ran out before it could be written is not sent. `input` is the input that ran the action (see [Input events](#input-events) for its fields); it is missing when the app was not told. The plugin answers each invoke once, in any order: `{"type":"result","request":7,"ok":true}` or `{"type":"result","request":7,"ok":false,"error":"the light is offline"}`. The error, cut to 512 bytes, is what the activity log shows.
3. At any time the plugin may send:
   - `{"type":"set_variable","id":1,"name":"light_state","value":"on"}`: sets a variable in every running module that declares it, as `osh` does. At most 10 a second, only names in `permissions.variables`, never `agent_decision` other than `none`. The app answers `{"type":"reply","id":1,"ok":true}` or `…"ok":false,"error":"…"}`.
   - `{"type":"log","message":"…"}`: kept in Settings > Plugins. At most 1 KiB each and 20 a second; more are counted and dropped.
   - `{"type":"ping"}`: the app answers `{"type":"pong"}`.
4. After 10 seconds without a line from the plugin, the app sends `{"type":"ping"}`. The plugin must send any line (`{"type":"pong"}`) within 5 seconds, or it is killed and restarted.
5. For an action with `"events": true`, the app also sends `event` messages, which are not answered (see [Input events](#input-events)).
6. When an if / else that tests one of its conditions runs, the app sends `{"type":"check","request":9,"condition":"is_on","params":{"entity":"light.desk"},"timeout_ms":3000,"input":{…}}`, answered with the same `result` plus `"value":true` or `false` (see [Conditions](#conditions)). Request numbers are shared with invokes.
7. For an action with `"image": true`, the app sends `appear` and `disappear`, which are not answered, and the plugin may send `set_image` and `clear_image`, answered with a `reply` (see [Key images](#key-images)).
8. With `permissions.secrets_at_start`, the app sends `{"type":"secrets","values":{"token":"…"}}` after `welcome` and again whenever one of the plugin's secrets is set or forgotten in Settings > Plugins. It is not answered (see [Secrets](#secrets)).
9. For a parameter with `"lookup": true`, the editor may ask for suggestions with `lookup`, answered with the same `result` plus `values` (see [Suggestions](#suggestions)).

**Ignore what you do not know.** A newer app may add fields to any message, and new message types. A plugin must ignore both, never fail on them.

## Input events

An invoke tells a plugin about the one gesture its action is bound to. With `"events": true` on the action, it also hears the rest of the input on the keys and controls bound to it, for example to hold a key (push to talk) or tell a knob's turn direction. A fader is heard only through an action with `"fader": true` (see [Faders](#faders)).

```json
{"type":"event","action":"talk","params":{"channel":"team"},"gesture":"released","control":{"module":"m4315","index":3}}
{"type":"event","action":"volume","params":{},"gesture":"counter_clockwise","control":{"module":"m003k","index":1}}
```

- **Which input.** A key or control is the action's while one of its bindings runs that action directly, as its own action (not as a step of a multi-action or an if / else). A gesture with no binding of its own there is sent as an `event`. A gesture bound to the action stays an `invoke`; one bound to anything else runs that, and the plugin is not told. So a key whose **Press** runs "Talk" sends its release as an event, but a release bound to an OBS action stays the OBS action's. When several of a plugin's actions are bound on one control, each that takes events hears it: once per distinct action and parameters, so the same action bound twice with different parameters hears it twice.
- **Keypad pages and dial functions.** A key is the action's only while its page is shown, and a release goes to the key that took the press even if the page changed meanwhile. The dial is the action's only while the function holding it is selected; a short press, which switches functions, is never an event there, and neither are the raw `pressed` and `released` that make up a click. Without dial functions the dial reports `pressed` and `released`, then `short_press` or `long_press` once the click ends, so an action bound to `long_press` hears the release before its invoke.
- **Fields.** `gesture` uses the profile's names: `pressed`, `released`, `clockwise`, `counter_clockwise`, `right`, `left`, `short_press`, `long_press`, `up`, `down`. `control` names the module (`m003k`, `m131e`, `m4315`, `m032le`) and the control's zero-based index. `params` are the bound action's parameters with variables filled in, so two keys bound to the same action can be told apart, but **without its secrets**.
- **Delivery.** In input order with the plugin's invokes, and after the invoke of the press that came before, since a release is handled once its press is answered. Only while the plugin is enabled, running and connected, and only from Live runs. Nothing is answered and nothing goes in the activity log. At most 50 a second per plugin: more are dropped, and the next one queued adds to the plugin's log how many were. Up to 64 events wait for a plugin that is busy and not reading its socket; more are dropped and counted. A slow reader is not disconnected for being slow, but it must still answer pings in time, and once more than 1 MiB is waiting for it, anything other than an event ends the connection. When the module falls far behind, a plugin's steps on one knob are merged into the latest. Treat each event as one step and do not count on hearing every one of a fast knob turn.
- **A press may have no release, and a release may have no press.** Only a key the action draws (see [Key images](#key-images)) is told when it goes away (a page switch, a profile stop, a switch to Test, a reconnect); other keys and controls are not, so a held key may never send its release. A release may come for a press made in a Test run, or for a press the module dropped because it had fallen far behind. Do not keep a key "on" forever waiting for one.

The example plugin's **Hold** action logs how long a key was held.

## Faders

A fader can run a plugin action whose manifest says `"fader": true`. Each move is an `invoke` like a press, with the fader's position in its `input`:

```json
{"type":"invoke","request":12,"action":"level","params":{"entity":"light.desk"},"timeout_ms":15000,"input":{"gesture":"position_changed","control":{"module":"m005s","index":2},"position":{"raw":63,"maximum":127}}}
```

- **Position.** `raw` from 0 (bottom) to `maximum` (top); `raw * 100 / maximum` is the percent. Read it from every invoke: the app sends where the fader is, never a change.
- **Pace.** A fader moves in many small steps. When the module falls behind, moves are merged and only the latest position is sent, so do not count on hearing every one. Answer each invoke once; a plugin that is still busy with an earlier move may answer the older ones at once and act on the newest.
- **What the app checks.** A fader's invoke of an action without `"fader": true` fails before the plugin hears it, with an error in the activity log, as when the plugin was updated to a version that dropped it.

## Suggestions

A text parameter with `"lookup": true` gets suggestions in the editor: when the user first clicks into the field, the app asks the plugin, and the field offers what it answers as a list to pick from while still taking any text.

```json
{"type":"lookup","request":14,"action":"run","param":"name","params":{"wait":true},"timeout_ms":5000}
{"type":"result","request":14,"ok":true,"values":[{"value":"Lights off","label":"Lights off"},{"value":"light.desk","label":"Desk lamp"}]}
```

- **When.** A lookup comes from the editor, not from a press, so the app starts the plugin for it if no Live run uses it (it must be enabled), and keeps it running for a minute after the last lookup. It asks again when the user asks for a refresh, or when another field of the same action changes.
- **Fields.** `action` (or `condition`) and `param` name the field. `params` are the action's other parameters as the editor holds them: variables **not** filled in and **no secrets**. A plugin that needs a secret to look things up should ask for `permissions.secrets_at_start`: the `secrets` message may arrive just after the first lookup, so wait for it a moment.
- **Answer.** `values` lists up to 500 entries, each with a `value` (what goes in the field: one line, up to 2048 bytes) and an optional `label` (shown beside it, up to 128 bytes). Others are dropped. The whole answer is one line like any other, so it must fit in 64 KiB: with long names, send fewer than 500, or the connection closes and the plugin restarts. A failure (`"ok":false,"error":"…"`) is shown under the field. The editor waits 5 seconds for the answer, after up to 10 seconds for the plugin to start.

## Conditions

A condition is a check an if / else asks the plugin when its key is pressed, as it reads OBS's state: "the desk light is on", "a meeting is running". In the editor, each enabled plugin's conditions are listed with the built-in tests under the plugin's name, with **Holds** or **Does not hold**. A condition goes in AND and OR groups and counts toward their limits like any other test.

```json
{"type":"check","request":9,"condition":"is_on","params":{"entity":"light.desk"},"timeout_ms":3000,"input":{"gesture":"pressed","control":{"module":"m4315","index":3}}}
```

- **Answer with `value`.** `{"type":"result","request":9,"ok":true,"value":true}` (or `false`) says whether the condition holds; the if / else compares it with the **Holds** / **Does not hold** the profile chose. `{"type":"result","request":9,"ok":false,"error":"the light is offline"}` says it could not be read. An `ok: true` answer without a boolean `value` fails with "the plugin answered a check without true or false". `value` on an invoke's result is ignored.
- **`check` is its own message.** A plugin with no conditions never gets one, and a plugin that does not know the type must ignore it, as any other. `condition` is the manifest condition's id; there is no `action`.
- **Parameters** arrive as an invoke's do: variables filled in, secrets added from the Keychain, `timeout_ms` what is left when the line is written. `input` is the press that ran the if / else.
- **A failure fails the press, and neither branch runs**: the plugin not enabled, not running or still starting, a required secret not set, 8 requests already waiting, no answer in time, `ok: false`, or no `value`. The activity log says which (`conditional could not read com.example.lights is_on: the light is offline; neither branch ran`). The else branch is never taken because a plugin is down.
- **Live only.** A Test run records the if / else without reading its test, so it never asks a plugin.
- **Time.** A check gets at most 3 seconds, or what is left of the sequence's 15 seconds when that is less. The module's other input waits meanwhile, as for an invoke. The first check that needs a secret the app has not read yet waits for the Keychain within those 3 seconds, so a Keychain prompt (macOS asking whether the app may use the item) can fail it; once read, the secret is held and later checks do not wait for it.
- **Only read, and answer fast.** A check may be asked at every press of a key. Nothing stops a check from changing things, but it should not: do that in an action. Answer from what the plugin already knows where it can.
- **Not on key faces.** A key face takes only variable tests, since asking a plugin at every redraw would be wrong. A plugin that wants to drive a face sets a variable with `set_variable` and the face tests that.
- **Order.** A module's checks and invokes reach the plugin in the order they were made, through the same path: the same manifest checks (against `conditions`), the same secrets, the 8-waiting limit. Across modules there is one exception: a request waiting for a Keychain read can be overtaken by another module's request whose secrets are already held.

The example plugin's **Pressed at least** condition holds once its **Count presses** action has counted to a number.

## Key images

An action with `"image": true` draws the keys bound to it, and the M131E dial screen: an album cover, a light's colour, a count, a gauge.

```json
{"type":"appear","key":"k12","action":"set","params":{"entity":"light.desk"},"control":{"module":"m4315","index":3}}
{"type":"disappear","key":"k12"}
{"type":"set_image","id":3,"key":"k12","image":"<base64 PNG or JPEG>"}
{"type":"clear_image","id":4,"key":"k12"}
```

- **Which keys.** An M4315 key is the action's while its first binding that applies to the unit runs the action directly, not as a step of a multi-action or an if / else. A binding for one serial counts only on that unit, so on other units the next binding that applies decides. Only while Settings > Module control lets the app drive the displays (not **Built-in animation**), and only in Live runs: a Test run never starts a plugin, so its keys show their own face.
- **The dial screen** is the action's while the current dial function's first binding that applies to the unit runs it directly (without dial functions, the dial's first binding that applies), and only while the profile's dial screen shows something (not **Off**). It is one key per dial function: `control` is `{"module":"m131e","index":0}`, and switching functions sends a `disappear` for the old function's key and an `appear` for the new one's, when it is a plugin's. The plugin's picture replaces whatever the dial would show (the function's name, a clock, CPU use, the profile's picture) while that function is current, turned with the dial like its own faces.
- **`appear` and `disappear`** are not answered. `appear` comes when a key comes on screen (the run starts executing, its page opens) and, for every key of the plugin on screen, just after `welcome`, so a restarted plugin learns them again. Its `params` are those when the key was shown: a variable that changes while the key is on screen sends no new `appear`. `disappear` comes when the key leaves the screen: another page, the run stops or switches to Test, the key is bound to something else. Only while the plugin is enabled, running and connected, and only for what the manifest accepts, as for an event.
- **Fields.** `key` is an id the app gives one key of one module run, kept while the run lasts and new for the next one; it says nothing else, so keep it only to answer with. `params` are as in an event: variables filled in, **no secrets**. `control` names the module and the key's index.
- **`set_image`** sets the key's picture: standard base64 of a 72×72 PNG or JPEG of at most 32 KiB; on the dial, 240×240 and at most 40 KiB (send a photo as a JPEG, lowering its quality until it fits). The app checks the size before decoding and the dimensions before the pixels, then re-encodes it as the module's baseline JPEG, so a plugin needs no JPEG encoder and the module never sees the plugin's bytes. A key of a Live run that is not on screen takes one too; the module shows it when its page opens. **`clear_image`** puts the key's own face back.
- **Replies.** Each is answered `{"type":"reply","id":3,"ok":true}` once the module took it, or `ok: false` with why: an unknown or stale key (its run ended, or a key the plugin was never sent an `appear` for, which includes another plugin's keys), a key of an action that no longer has `image`, a key that needs a newer version of the plugin, a run that is not Live, a bad picture, a message without a `key`, too many, the plugin stopping while its picture was prepared, or the module's own refusal.
- **Limits.** At most 20 `set_image` and `clear_image` a second per plugin, the two counted together; more are refused, and the next one taken adds to the plugin's log how many were. At most 32 of a plugin's requests wait for one module run; more of its own are refused until the run catches up. Each plugin's requests wait in a line of their own, taken in turn, so one plugin's backlog does not hold up another's. Send a picture when it changes, not on a timer. The dial is redrawn at most about six times a second for a plugin's picture (150 ms apart), so of several pictures sent in that time it shows the last.
- **What wins on a key**, from the top: the pressed dim, a running timer's countdown, a key face whose condition holds, the plugin's image, the key's own artwork, the generated icon and label. So a face the user set still overrides the plugin, and a press still dims its picture. The image is turned with the module like any other.
- **Images last only for the run.** They are never saved in the profile. When the plugin stops or restarts, for any reason, its images are cleared from every run it drew on, and the new process draws only the keys it is sent an `appear` for; when the run stops or switches to Test, they are gone. Draw again after the next `appear`.
- **In the editor** the key shows its own face, which is also what shows in Test, before the plugin's first image and after it stops. The inspector says the plugin draws the key while a Live run uses it, and the first-enable dialog says which actions draw their keys.

The example plugin's **Counter** action draws its press count on its keys, as a PNG made with the standard library. Now Playing draws the cover on the dial, and Claude Code a round context meter.

## How a press reaches the plugin

1. The module service runs the `plugin` action. With variables listed, it fills them in; a filled-in text that breaks the rules (one line, no control or invisible characters, at most 2048 bytes, 8192 for all text) fails the press before anything is sent.
2. The service writes a `plugin_invoke` record on its stdout (`plugin_check` for a condition, which the app sends as `check` and checks against `conditions`). The app fills in the action's secrets from the Keychain, checks the invoke against the installed manifest (installed, at least `min_version`, the action exists, every parameter is declared and fits, required ones are present, only parameters that allow it take variables) and sends `invoke`.
3. The plugin's `result` goes back to the service as a `plugin_result` control request. A press fails when the plugin is not enabled, not running or still starting, a required secret is not set, has 8 invokes waiting, stops before answering, or answers later than 15 seconds (as a step of a multi-action or if / else, what is left of the sequence's 15 seconds).

While a press waits, other presses on the same module wait behind it, as for `run_program`.

## The action in a profile

```json
{ "type": "plugin", "plugin": "com.example.lights", "min_version": "1.2.0", "action": "toggle",
  "params": { "entity": "light.{{room}}" }, "variables": ["entity"] }
```

A plugin condition is a test of an if / else, written as the single key `plugin`, with the fields of a plugin action, `condition` for `action`, and `value`, the answer it holds for:

```json
{ "type": "conditional",
  "when": { "plugin": { "plugin": "com.example.lights", "min_version": "1.2.0", "condition": "is_on",
    "params": { "entity": "light.{{room}}" }, "variables": ["entity"], "value": true } },
  "then": [ … ], "else": [ … ] }
```

`variables` lists the text parameters whose references are filled in; the editor manages it (a parameter that allows variables is listed exactly when it holds `{{`). Every reference must name a declared variable, or the profile is refused when it loads. A profile that uses a missing plugin, or one older than `min_version`, still loads; that key's press fails with the reason.

The same holds for a plugin condition. A Live run starts a plugin that a profile only ever asks a check.

The Execute confirmation names each plugin action and plugin condition with its parameters and the variables that feed it (a condition also with the answer it holds for and its minimum version), and rates the profile high risk. A Live run whose saved profile adds a plugin action or condition, or changes one's plugin, action or condition, parameters, variables or (for a condition) the answer it holds for or its minimum version, pauses for a new confirmation. A JSON import holding a plugin action or condition runs as a dry run until it is reviewed and allowed. Preset packs and starters cannot hold one.

## Not built yet

- Images on keys and dial functions that run a plugin action only as a step; keeping a plugin's images across runs or restarts.
- Plugin conditions on key faces, caching of a plugin's answers, and conditions that answer anything other than true or false.
- `.zip` archives, drag and drop onto Settings > Plugins, a registry and update checks (step 6b), signature checks of a plugin's author, and an optional `"background": true` plugin that runs without a Live profile (later).
- Plugins on Windows or Linux.
