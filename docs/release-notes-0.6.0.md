# OpenStreamHub 0.6.0

Twitch: twelve actions for your own channel, from chat messages and chat modes to title, markers and clips. Also new: a Quick map that draws what every control does, tooltips in the workspace, and export to the official `.mhz` format. An unofficial macOS app for Cooler Master MasterHUB modules, independent of and not endorsed by Cooler Master.

> [!IMPORTANT]
> This build is **not signed or notarized**, like earlier releases. On first launch, use **System Settings → Privacy & Security → Open Anyway**. See [Install](https://github.com/goniszewski/OpenStreamHub#install). Unsigned builds count as a new app after each update, so macOS may ask for Accessibility, Automation and Input Monitoring again.

## What is new

- **Twitch.** One **Twitch** entry in the action picker with twelve operations: send a chat message, clear chat, switch emote-only, followers-only, slow and subscriber-only chat and Shield Mode, play an ad, set the stream title and category, add a stream marker, create a clip and open the last one. All act on your own channel only.
- **Setting up Twitch.** It is off by default. Register your own Twitch app at [dev.twitch.tv/console](https://dev.twitch.tv/console) (Client Type **Public**, an HTTPS redirect URL such as `https://localhost`), paste its Client ID in **Settings → Twitch** and choose **Sign in with Twitch**: Twitch opens in your browser, where you approve the code the app shows. Sign-in tokens are kept in the macOS Keychain, and the app renews them. A profile imported from JSON that posts a chat message is dry run only until you allow it.
- **Quick map.** A header button draws the open profile: its modules, a number on each bound control and a legend of what each does, with keypad folders marked. Save or copy it as SVG.
- **Tooltips.** Hover or keyboard-focus a control in the workspace to see the actions assigned to it and what they do.
- **Export to `.mhz` (experimental).** **Export .mhz** in Manage profiles writes a profile in the official format. If anything in it cannot be represented, nothing is written and each such control is listed ([details](https://github.com/goniszewski/OpenStreamHub/blob/master/docs/importing-masterhub-profiles.md#exporting-to-mhz)).
- **Reviewing imports.** When an import is dry run only, the notice now has a **Review and allow** button.

## Fixes

- Stop, switching Module control to Built-in animation, and Quit bring the keypad's and dial's built-in animation back. When the app restarts a run by itself (a crash, a profile or Test/Live switch, sleep), the screens go black instead.
- A keypad or dial that ignores the switch to software mode is reset over USB by the app, which asks you to replug it only if that fails.
- A Live run that started by itself now pauses for your confirmation when a saved change adds something the profile can do.
- Switching OBS or Streamlabs off in Settings now stops running profiles from using it. After switching it back on, start the profile again. Switching Twitch off or signing out does the same.
- When a profile switch fails, the notice is shown as an error and says why.
- Streamlabs error messages no longer include internal resource ids.

## Experimental

These are built and covered by automated tests, but treat them as experimental:

- **Twitch:** stream title and category, ads, stream markers, creating and opening clips, and renewing the sign-in after it expires (about 4 hours). Sign-in, chat messages, the four chat modes, Shield Mode and clear chat were checked on a real channel.
- **Streamlabs Desktop:** all of its actions.
- **OBS Studio:** streaming, scenes, scene collections, profiles, filters and source visibility.
- **Official `.mhz` files:** import and export with files from the Windows app.

## Known limits

- **Now Playing** is not yet checked on a key of a real M4315 or with Spotify, **Claude Code** not yet in Terminal, and the Twofold demo not yet with a roller module.
- **A plugin runs as you.** It can do anything you can, including using the network; the permissions it lists are shown, not enforced, apart from the variables it may set. Install plugins only from authors you trust.
- **Intel build:** cross-compiled on an Apple Silicon Mac, ad-hoc signed, and not launched on Intel hardware or under Rosetta.
- Interface language is English only.

## Requirements

macOS 12.3 or later, Apple Silicon or Intel. Builds are per architecture; pick the matching `.dmg`. Plugins written in Python, such as Now Playing and Claude Code, use `/usr/bin/python3`, which comes with the Xcode command-line tools.
