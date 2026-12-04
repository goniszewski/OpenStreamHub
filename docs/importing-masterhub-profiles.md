# Importing official MasterHUB profiles

OpenStreamHub can import a profile exported by the official MasterHUB app for Windows (a `.mhz` file), or the `.zip` of several `.mhz` files that the official app writes for a multi-profile export. The format and the mapping rules are in [the `.mhz` format analysis](research/masterhub-mhz-format.md). The importer is experimental with real exports: its tests use synthetic files.

## How to import

1. Open **Manage profiles** (next to the profile switcher in the app header) and choose **Import official .mhz**, or drop the file onto the workspace.
2. Read the report. While the profile is still dry run only, its banner can reopen the report of the latest import of this app session; after a restart or another import it is gone. It lists every control in the file: imported, imported with changes, or left unbound, and why. Values are shortened: a program path shows only its file name, a web address only its `scheme://host`, and text only its length.
3. The new profile opens. It is always a new profile named `<name> (imported)` (or `(imported 2)`, and so on). An existing profile is never changed or overwritten.

## Dry run only until you allow it

An imported profile runs only as a dry run. The **Execute actions** mode is unavailable for it in the Run panel, and the session manager refuses to start, resume or switch an executing run into it, whether by Start, by a focused-app rule or by a profile key. Anything derived from it in this app stays dry run only too: an edited draft (also one recovered after a crash), a duplicate, a copy saved over another profile, a JSON export made here (also of unsaved edits) and imported again, and the open draft after you delete it.

If the list of imported profiles is ever missing or damaged, no profile can run with actions and the profile manager says so. Choose **Mark all profiles as needing review** to continue; every profile then runs only as a dry run until you allow it again. If the app also cannot read its marker file, it says so; to recover by hand, quit OpenStreamHub, replace `profiles/.imported-profiles` in the app data folder with an empty file, start the app again and choose **Mark all profiles as needing review** (imported profiles you deleted earlier are then no longer tracked). Never delete `imported-profiles.json` or the marker to recover: that would make every profile runnable. Content of imported profiles you deleted earlier stays dry run only too: a second copy of those fingerprints is kept beside the profiles.

To let it run actions:

1. Open it with **Manage profiles** and review its bindings. Save or discard any changes first. While the list of imported profiles cannot be read, saving an existing profile or a copy of one is refused; only brand-new profiles can be saved until you recover.
2. Choose **Allow this imported profile to execute actions…**. The confirmation names the profile and lists everything it can do: pasted text (shown in full), web pages, screenshots, shortcuts and multi-step sequences.
3. Tick the acknowledgement and choose **Allow actions**. Starting a run with actions still asks for confirmation every time.

## What is imported

- Keyboard shortcuts, when every key has a macOS equivalent. Windows shortcuts are kept as they were (Ctrl stays Control, Win becomes Command), so review them: on macOS the same command usually uses Cmd.
- Web addresses that pass the URL rules, text snippets, volume and mute, media keys, undo/redo, screenshot, profile next/previous, multi-step actions whose every step maps, folders and pages (as keypad folders), key labels, knob and roller volume or shortcut sides, dial functions and fader volume.

## What is never imported

Program launches and closes (`app-files`), recorded macros, timers, clocks, lighting and brightness, OBS, Twitch, Discord, Streamlabs and Master CTRL actions, application scripts, images and GIFs, colours and fonts. These controls stay unbound and are listed in the report. A multi-step action with any such step is left unbound as a whole. Device serial numbers and module identifiers from the file (wherever they appear in it, including on individual keys) are never stored, nor are the paths of program launches. Text snippets, web addresses and key labels are imported as they are (labels and names lose invisible characters, and anything containing a device serial is left out).

## Exporting to `.mhz`

**Export .mhz** (next to **Export** in Manage profiles) writes the current profile — including unsaved edits — as an official single-profile `.mhz` file in the app's exports folder, named `<profile>-<timestamp>.mhz` like the JSON exports, and keeps the newest 20 per profile. The file is a ZIP with one entry named `profile<id>_<baseSerial>`: the id is a short number derived (CRC-32) from the saved profile's id when the draft came from one, else from the content — a label for the file name, not a unique id (collisions are possible, a content-derived one changes with each edit), and the importer never reads it back. The base serial is the connected base's serial (a fixed placeholder when no base is connected, which is fine because a file import remaps module sections by position and never requires a matching serial). The implementation is in `src-tauri/src/mhz/export.rs`; it has been validated only by round-tripping through our own importer (everything bound round-trips exactly, except the two dial shapes in the last bullet), never against the official Windows app.

Export is experimental with the official Windows app: its tests re-import the file with our own importer.

What the export carries and what it does not:

- Every action the importer can produce maps back to its official `btnFunc` and fields: shortcuts, web addresses, text, multi-step actions, profile next/previous, volume and mute on keys, volume steps and shortcuts on knob, roller and dial sides, media keys, undo/redo, screenshot, the twelve Twitch actions (toggle form), and fader volume. Key labels and page structure map back too (folders become one-level `new-folder` tiles, the page chain becomes `next-page` links, with a Back tile in slot 1 of every child page).
- **Anything the official format cannot represent refuses the whole export** with a per-item list (where each control is and why), in the spirit of the import report: OBS, Streamlabs, Discord, plugins, app launches, program and terminal commands, macros, timers, conditionals, variable actions, absolute volume, volume steps whose magnitude is not the ±5% step the importer reads back, keypad-named shortcut keys, per-serial bindings, several bindings on one rotation direction (the format holds one action per direction), mute on a rotating control, and folders nested deeper than one level. Nothing is ever silently left unbound.
- Key pictures, dial images and animations, colours, fonts, key faces, dial display, screen brightness and declared variables are not written; the official file carries bindings and labels only, and tiles are written with empty image fields (a profile without images is a valid `.mhz`). Module sections are keyed by synthetic serials, because our profiles store no module serials.
- **Two dial shapes round-trip with a representation change** (behaviour on the device is identical and nothing bound is lost): a profile with flat dial bindings — no dial functions — exports as the official single-dial shape, which imports back as one dial function with the same rotation actions; and dial functions that are all unbound export as named empty functions, which import back as no dial functions (the importer drops a function list in which nothing is bound).
- Like the JSON export, the file contains whatever the profile has; plugin secrets are stripped and never exported. A dry-run-only (imported) profile is **not** refused: exactly as with the JSON export, the exported content's fingerprint is flagged first, so re-importing it stays dry run only. An `.mhz` import is always dry run only anyway, whatever the file contains.

## Limits

A file larger than 32 MiB, an archive with unexpected or unsafe entries, encryption, more than 256 entries, a decompression bomb, a profile JSON over 16 MiB, invalid or deeply nested JSON, a file naming more than 64 device serial numbers, or more than 8 profiles in a multi-profile `.zip` is refused as a whole, and no profile is created. Images inside the archive are skipped without being read. The report lists at most 1,000 controls and stays under 512 KiB; controls past that are counted but not listed. An export refuses, listing at most 100 controls, when the profile holds an action the official format cannot represent.

## Residual risks

The dry-run rule follows profiles by a fingerprint of their contents and by where a draft came from. It cannot follow content that leaves this app's control:

- A JSON file edited by hand (or by another tool) after export, or a profile written outside this app, has a new fingerprint and imports as an ordinary profile, unless it holds a key that opens a terminal and runs a command (`terminal_command`) runs a program (`run_program`) or asks a plugin to act (`plugin`): such a JSON import is dry run only until you allow it, whatever its fingerprint.
- Copying the profile folder elsewhere without its hidden files (the `.imported-profiles` marker) and without `imported-profiles.json` loses the record of which profiles were imported.
- Twins (for example the same file imported twice) share a fingerprint. Allowing one of them clears that shared fingerprint: the other twin still shows as dry run only and stays blocked by its own record, but a copy of it saved without its source (for example a re-imported export) can then run. The reverse also happens: exporting the twin that is still dry run only flags the shared fingerprint again, so the allowed twin becomes dry run only again until you allow it once more.
- The list keeps at most 1,024 records and 4,096 fingerprints. Past that, only records of deleted profiles are dropped (oldest first), and a fingerprint is never dropped while any saved profile has that content (with or without a record): first fingerprints nothing names, then those of deleted profiles, and fingerprints of exported files last. If the caps still cannot be met, the save, import or export is refused instead.
- Profiles deleted while the list could not be read are remembered for the recovery action (up to 1,024).
- An export only stays flagged when this app knows where the draft came from. A request that omits or spoofs the draft's source (`sourceProfileId`) is trusted for what it says; content that matches a flagged fingerprint is still caught.
- Exporting edited content whose source is flagged flags that content wherever it appears, so an ordinary profile with exactly the same bindings becomes dry run only too (an expected false positive).
- A diagnostic bundle can include the open profile with its text and web addresses redacted. That profile is different content, so importing it from the bundle creates an ordinary profile that is not dry run only (its shortcuts and structure can then run like any profile you made, after the usual Execute confirmation).
- The app cannot prove that a person clicked **Allow actions**; the confirmation is that step.
- An imported profile with no binding at all is tracked only by its id and by drafts opened from it, never by its contents, so a blank new profile is not dry run only.
- When more than 128 profile files exist, deleting an imported profile leaves its record as if the profile still existed (the list cannot be updated safely); it stays dry run only and takes one of the 1,024 records until the extra files are removed.
- The profile list shown in the app trusts each file's modification time and size: a file rewritten outside the app with exactly the same size and time keeps its old summary until it changes again. Flags by id still apply, and allowing a profile always re-reads and re-hashes the file.
- Two different profiles that happen to have identical bindings share a fingerprint: if one is dry run only, the other is too (an expected coincidence, not a leak).
