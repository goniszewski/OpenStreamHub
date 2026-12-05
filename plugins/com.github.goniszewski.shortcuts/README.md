# Shortcuts

An OpenStreamHub plugin that runs the shortcuts of the macOS **Shortcuts** app from a key: HomeKit scenes, Focus modes, file actions, anything you have built there. The key shows the shortcut's name and how its last run went.

| Action | Does |
| --- | --- |
| **Run a shortcut** | Runs the shortcut named in **Shortcut**, with **Text to give it** as its input when set. With **Wait for it to finish** on (the default), the press succeeds or fails with the shortcut, so a failure shows in the activity log. Off, the press is done once the shortcut has started, and the key shows how it ended. **Put its output in the variable shortcut_output** sets that profile variable to what the shortcut outputs (as text, at most 1 KiB). |

| Condition | Holds when |
| --- | --- |
| **A shortcut answers yes** | The shortcut outputs yes, true, on or 1. No, false, off, 0 or nothing at all is no; any other output fails the check. It has the condition's time, about 3 seconds, so keep these shortcuts quick. |

The key shows a play mark while ready, dots while the shortcut runs, a check for 3 seconds after it is done, and a cross for 6 seconds after it failed. A name the Shortcuts app does not have shows **not found**, and Settings > Plugins logs the closest names. Names match as the Shortcuts app matches them, without regard to letter case. On the M131E dial the same face shows enlarged.

Both fields take `{{variables}}`, so one key can run a shortcut picked by the profile.

Requires OpenStreamHub 0.5.0 or later, macOS 12 or later (for the `shortcuts` command) and `/usr/bin/python3` (it comes with the Xcode command-line tools). Status: unit-tested with a fake `shortcuts` command; not yet tried on a Mac.

## Install

1. In OpenStreamHub, open **Settings > Plugins**, choose **Install…**, pick this folder (`plugins/com.github.goniszewski.shortcuts` in a copy of the repository) and choose **Install and enable**.
2. Bind a key's **Press** to the **Plugin** action (Apps & web), with **Shortcuts** as the plugin and **Run a shortcut** as its action, type the shortcut's name as the Shortcuts app shows it (with an OpenStreamHub newer than 0.6.0, clicking into the field lists your shortcuts to pick from), and run the profile in **Live**, with Settings > Let OpenStreamHub drive the display set to **App**.

The first time a shortcut does something that needs a permission (control another app, read files), macOS or Shortcuts asks, as when you run it from the Shortcuts app.

## Limits

- A press has about 15 seconds. A shortcut that takes longer fails the press when **Wait for it to finish** is on; turn it off for long ones. A shortcut not waited for is stopped after 10 minutes.
- One run of a shortcut at a time: a press while it still runs fails with "still running".
- Shortcuts that ask a question or show a menu wait for you in the Shortcuts app's window.

## What it does on your Mac

It runs `/usr/bin/shortcuts list` (at most every 30 seconds while one of its keys is on screen or a press needs it, and again when a press names a shortcut it did not find) and `/usr/bin/shortcuts run`, and draws keys with AppKit (`render.js`). It keeps nothing and uses no network itself; your shortcuts do what they are built to do.

## Tests

From this folder: `/usr/bin/python3 -B -m unittest discover -s tests`. The `shortcuts` command is faked, so no test runs a shortcut; one test draws every key face with `render.js` (macOS only).
