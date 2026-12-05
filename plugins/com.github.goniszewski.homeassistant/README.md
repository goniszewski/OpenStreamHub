# Home Assistant

An OpenStreamHub plugin for [Home Assistant](https://www.home-assistant.io). Keys and controls toggle lights, switches and other entities, run scenes and scripts, and show each entity's state; if / else can test it.

| Action | On a key | On a knob, the dial or a roller | The key shows |
| --- | --- | --- | --- |
| **Toggle or run an entity** | Toggles it, or runs it (see below) | Turning changes it by the step; pressing toggles | The state: a lit lamp in the light's colour, an unlit ring, a sensor's value |

**On a fader** (the 5-fader module, with an OpenStreamHub newer than 0.6.0), **Toggle or run an entity** sets the entity to the fader's position: a light's brightness (all the way down turns it off), a media player's volume, a cover's position, a fan's speed, and an `input_number` or a thermostat across its own range. Other entities fail the move. Quick moves send only where the fader ended up.

| **Call a service** | Calls any service, such as `light.turn_on` with `{"brightness_pct": 40}` | The same, on the gesture it is bound to | Its own face |

| Condition | Holds when |
| --- | --- |
| **Entity is on** | The state is one of `on`, `open`, `opening`, `playing`, `home`, `unlocked`, `unlocking`, `active`, or a heating or cooling mode |
| **Entity state is** | The state equals the text given, such as `open` or `above_horizon` |

## What a press and a turn do

| Domain | Press | Turn (by **Step per turn**, 10% by default) |
| --- | --- | --- |
| `light` | Toggle | Brightness up or down (down past 0 turns it off) |
| `switch`, `fan`, `input_boolean`, `automation` and others | Toggle | Fan: speed. Others: nothing |
| `scene`, `script` | Run | Nothing |
| `button`, `input_button` | Press | Nothing |
| `lock` | Unlock when locked, else lock | Nothing |
| `cover` | Open or close | Position (open or close when it reports none) |
| `media_player` | Play or pause | Volume |
| `counter` | Count up by one | One of the counter's own steps |
| `input_number` | Redraws the key | One of the entity's own steps |
| `climate` | Toggle | Target temperature, by the thermostat's own step |
| `sensor`, `binary_sensor`, `weather`, `input_text`, `input_datetime` and other read-only domains | Redraws the key | Nothing |

Clockwise, right and a roller's up go up; the other way goes down. A fast turn is merged into one change.

## Setup

1. In Home Assistant, open your profile (your name, bottom left), then **Security**, and under **Long-lived access tokens** choose **Create token**. Copy it.
2. In OpenStreamHub, open **Settings > Plugins** and choose **Install…**. Pick this folder, `plugins/com.github.goniszewski.homeassistant`, in a copy of the repository (the release page's **Source code (zip)**, unzipped, has it). Review what it declares, then choose **Install and enable**.
3. In **Settings > Plugins**, set **Address** to your server (such as `http://homeassistant.local:8123`) and **Long-lived access token** to the token. Both are kept in the macOS Keychain and shared by every key of this plugin, so the plugin talks to one Home Assistant server. The address is a secret on purpose: a profile you import cannot point your keys, and your token, at another server.
4. Bind a key's **Press** to the **Plugin** action (Apps & web), with **Home Assistant** as the plugin and **Toggle or run an entity** as its action. Set the entity (such as `light.desk`; Home Assistant shows it under **Settings > Devices & services > Entities**). With an OpenStreamHub newer than 0.6.0, clicking into the field lists your server's entities to pick from once the address and token are set; **Call a service** lists services the same way. Run the profile in **Live**, with **Settings > Let OpenStreamHub drive the display** set to **App** so the app draws the keys.

**Keys show the state as soon as the profile runs.** The plugin asks for its secrets at start (the `secrets_at_start` permission, named when you enable it), so the app sends the address and token when the plugin starts and again when you change either in Settings > Plugins; the plugin keeps them in memory only. A key that shows **set up** is waiting for both to be set. With an app older than this permission, the keys show **press once** instead: press any key bound to this plugin once (or run an if / else that tests it), and from then on every key shows its state, and knob turns work too.

## What it does on your Mac

- **Talks only to the address set in Settings > Plugins**, over Home Assistant's REST API (`/api/states/<entity>` and `/api/services/<domain>/<service>`), with the token as a bearer token. A redirect is refused rather than followed, so the token is never sent elsewhere. Use `https://` for a server outside your network.
- **Reads each entity on screen every 2 seconds**, and just after each press or turn. With many keys on screen that is one request per entity every 2 seconds.
- **Draws keys** with AppKit through `osascript -l JavaScript render.js`, as 72×72 PNGs (240×240 on the dial). The last key drawn is kept in its data folder (`OSH_PLUGIN_DATA/keys`).
- **A press is answered once Home Assistant has answered**, so a failure (the token refused, an unknown entity, the server offline) fails the press with the reason in the activity log. Input events and turns have no answer: their failures go to the plugin's log in Settings > Plugins.
- **Turns that wait too long are dropped.** If Home Assistant takes more than 5 seconds to get to a turn, that turn is dropped and logged rather than run late.

Requires OpenStreamHub 0.5.0 or later, macOS, and `/usr/bin/python3`, which macOS installs with the Xcode command-line tools. Status: unit-tested against a fake server, and run end to end against a fake Home Assistant and a fake app socket. Not yet checked against a real Home Assistant or on real keys.

## Tests

From this folder: `/usr/bin/python3 -B -m unittest discover -s tests`. Home Assistant is faked, so the tests contact no server; on macOS one test draws every face with `render.js`.
