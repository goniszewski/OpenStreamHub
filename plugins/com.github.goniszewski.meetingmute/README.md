# Meeting Mute

An OpenStreamHub plugin that mutes your microphone and turns your camera on or off in meetings. Its key shows whether you are muted: red with a slashed microphone when muted, green when live.

| Action | On press |
| --- | --- |
| **Microphone: mute, unmute or push to talk** | Depends on **On press**: mute or unmute, talk while held, mute, or unmute |
| **Camera: on or off** | Turns the camera on or off |

| Condition | Holds when |
| --- | --- |
| **Microphone is muted** | You are muted in Zoom, or the Mac's input volume is 0 |
| **In a Zoom meeting** | Zoom is running and in a meeting |

## Meeting apps

| App | How | Shows the state | Push to talk |
| --- | --- | --- | --- |
| **Zoom** | Clicks **Mute audio** / **Unmute audio** and **Start video** / **Stop video** in Zoom's **Meeting** menu, which works without bringing Zoom to the front. The items are found by their shortcuts (Command-Shift-A and Command-Shift-V), so Zoom can be in any language | Yes, read from the same menu, when Zoom is in English | Yes, when Zoom is in English |
| **The Mac's microphone** | Sets the Mac's input volume to 0, and back to its earlier level. This silences the microphone for every app, such as Google Meet in a browser, Teams, Discord or Slack, but the app's own mute button does not change | Yes (muted is an input volume of 0) | Yes |
| **Microsoft Teams** | Brings Teams to the front for a moment and sends its shortcut (Command-Shift-M for the microphone, Command-Shift-O for the camera), then gives the front back to the app you were in | No: Teams retired the local API that reported it in June 2026, so the key only shows whether Teams is running | No |
| **Auto** (the default) | Zoom while it is in a meeting, otherwise the Mac's microphone | Yes | Yes |

**Push to talk** (**On press: Talk while held**) unmutes while the key is held and mutes again when it is released, or when the key leaves the screen while held. It works on a key's **Press**, with the key drawn by this plugin. Anywhere else, such as a step of a multi-action, a knob's press, or the **Built-in animation** display mode, a press mutes or unmutes instead, since the release may never come.

## Limits

- **Zoom's state needs Zoom in English.** In another language a toggle still works (the items are found by their shortcuts), but the key cannot show whether you are muted, and **Mute**, **Unmute** and push to talk fail on the Zoom choice. **Auto** uses the Mac's microphone for those instead. If you changed Zoom's Command-Shift-A or Command-Shift-V shortcuts, the items are found by their English names.
- **A muted Mac microphone stays muted** after OpenStreamHub or the plugin quits, since it is the Mac's own input volume. Press the key again, or raise the input volume in System Settings > Sound.
- **Teams has no state**, so a Teams key cannot show or test whether you are muted, and only **Toggle** works with it (Mute, Unmute and push to talk fail with the reason).

## Install

1. In OpenStreamHub, open **Settings > Plugins** and choose **Install…**. Pick this folder, `plugins/com.github.goniszewski.meetingmute`, in a copy of the repository (the release page's **Source code (zip)**, unzipped, has it). Review what it declares, then choose **Install and enable**.
2. Bind a key's **Press** to the **Plugin** action (Apps & web), with **Meeting Mute** as the plugin and **Microphone: mute, unmute or push to talk** as its action. Leave its **Release** unbound. Run the profile in **Live**, with **Settings > Let OpenStreamHub drive the display** set to **App** so the app draws the key.

Zoom's menu and Teams' shortcut use System Events, so macOS asks once whether OpenStreamHub may use the Accessibility features (allow it in System Settings > Privacy & Security > Accessibility) and control System Events (Automation). The Mac's microphone needs neither.

## What it does on your Mac

- **Reads the state every second** while one of its keys is on screen, and just after each press: `pgrep` checks whether Zoom or Teams is running (it never starts them), then `osascript meeting.applescript` reads Zoom's Meeting menu or the input volume.
- **Keeps the input level** it muted from in its data folder (`OSH_PLUGIN_DATA/input-level`), so unmuting brings it back even after a restart. If none is known, unmuting sets 75.
- **Draws keys** with AppKit through `osascript -l JavaScript render.js`, as 72×72 PNGs (240×240 on the dial).
- **No network.**
- **A press is answered once done**, so a failure (no meeting, no permission) fails the press with the reason in the activity log. A push-to-talk release has no answer: its failures go to the plugin's log in Settings > Plugins.

Requires OpenStreamHub 0.5.0 or later, macOS, and `/usr/bin/python3`, which macOS installs with the Xcode command-line tools. Status: unit-tested with Zoom, Teams and the input volume faked. Not yet checked against a real Zoom or Teams meeting, or on real keys. Zoom's menu item names have changed case between versions, so they are matched in any case. Finding the menu by its shortcuts is unit-tested only.

## Tests

From this folder: `/usr/bin/python3 -B -m unittest discover -s tests`. Nothing is muted: the apps are faked. On macOS one test draws every face with `render.js` and one compiles `meeting.applescript`.
