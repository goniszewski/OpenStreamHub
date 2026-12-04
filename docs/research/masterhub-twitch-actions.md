# MasterHUB 1.0.0.113: official Twitch actions

Analysis date: 23 November 2026. Purpose: pin down what the twelve official "Twitch Studio" actions send, and whether OpenStreamHub can add them the way the OBS, Streamlabs and Discord actions were considered ([OBS actions](masterhub-obs-actions.md), [Streamlabs actions](masterhub-streamlabs-actions.md), [Discord](masterhub-discord-feasibility.md)). Static, text-only reading of the extracted sources; nothing was executed and Twitch was never contacted. Provenance is in [app features](masterhub-1.0.0.113-app-features.md#provenance).

The official ZIP was downloaded again on 23 November from the recorded link. Its SHA-256 matched `cf9aef83…0d83f`, and the renderer map (`79da9c6d…`) and `background.js` (`d3139e72…`) hashes matched the recorded values. The renderer sources were rebuilt from `js/app.c762092d.js.map` into a scratch folder outside the repo.

Paths are relative to `sources/src/`. `App.vue` line numbers are the executor (`case "<action>":`); `plugins/Twitch.js` holds the Helix calls; the sign-in server is in `background.js` (minified, so no line numbers).

**Verdict: feasible for personal use, but the first action that touches the network changes the app's posture.** Every Twitch action is a call to a remote service with a user token, unlike OBS and Streamlabs (loopback) and Discord (a local socket). Nothing in the official protocol is hard to reproduce. The blocker is policy and trust, not protocol: the official app ships a Twitch client secret to every user, and we cannot do that. See [Design for OpenStreamHub](#design-for-openstreamhub).

## Connection model of the official app

- **Sign-in.** `openTwitchLoginPage` (`plugins/Twitch.js` l.1-26) builds an `https://id.twitch.tv/oauth2/authorize` URL (authorization-code flow) with the client id from the build environment, the redirect `VUE_APP_TWITCH_CLIENT_REDIRECT_URI`, a **constant `state` value** (`Some32BitsHashNumber`, so it gives no CSRF protection) and eight scopes:
  `channel:edit:commercial channel:manage:broadcast chat:edit chat:read clips:edit moderator:manage:chat_messages moderator:manage:chat_settings moderator:manage:shield_mode`.
- **Code exchange runs in the main process.** `background.js` starts a local Express server and serves `GET /auth/callback/:sns`. For `twitch` it posts the code to `https://id.twitch.tv/oauth2/token` with a hard-coded client id, a **hard-coded client secret** and the redirect `http://localhost:4040/auth/callback/twitch`, then reads the user from Twitch and sends `TWITCH_LOGIN` (`id`, `username` = `login`, `access_token`, `refresh_token`) to the renderer. The Discord callback is in the same handler and also has a hard-coded secret. Neither is reproduced here and neither must be copied into this project. Whether they are live is unknown.
- **Storage.** The renderer keeps accounts in the Vuex store at `sns.twitchAccounts` (`store/index.js` l.182; `App.vue` l.7391 handler), with plain `access_token` and `refresh_token` fields. Whether that store is written to disk, and where, was not checked.
- **Per action: validate, then maybe refresh.** Every function in `plugins/Twitch.js` first calls `GET https://id.twitch.tv/oauth2/validate` (`Authorization: OAuth <token>`). Only if the status is 401 it refreshes with `grant_type=refresh_token` plus the client id **and the client secret** from the build environment (`VUE_APP_TWITCH_CLIENT_SECRET`, l.40-56), and stores the new tokens through `refreshTokenFunc`. A failed refresh is not checked: the next request just goes out with `undefined`.
- **Helix calls** carry `Authorization: Bearer <token>` and `Client-Id`. Every moderator call passes `moderator_id` equal to `broadcaster_id`, both the signed-in user's own id, so the actions only work on the user's own channel.
- **Chat messages do not use Helix.** `plugins/TwitchChatSingleton.js` opens a long-lived `tmi.js` client (IRC over WebSocket) for the signed-in user's own channel, with the access token as the IRC password. It is created when an account is selected (`mixins/twitchMixin.js`). If sending fails, it refreshes the token, reconnects and sends once more.
- **One connection, state in the key glyph.** The toggle actions return the new state and the executor passes it to `changeOnImage` for every key bound to the same action. Our client would not keep a connection or subscribe to anything, so a glyph would show only what the last press set.

## The 12 actions

All take `display: ["15keys", "15keys-multi-tasking"]` (keypad keys and multi-task steps only, no dial, knob or roller; `store/module/masterHub.js` l.714-905).

| # | Official action | Request sent | Profile `func` fields | Semantics and quirks | `App.vue` |
| --- | --- | --- | --- | --- | --- |
| 1 | `chat-message` | IRC `PRIVMSG` to `#<own username>` through `tmi.js` | `twitchMessage` | Own channel only. Throws if no account has been selected yet, because `mainApp.twitchChatPlugin` does not exist until then. | l.2234 |
| 2 | `clear-chat` | `DELETE /helix/moderation/chat?broadcaster_id&moderator_id` | none | No `message_id`, so it clears the whole chat. No confirmation, no result check. | l.2240 |
| 3 | `emote-chat` | `GET`, then `PATCH /helix/chat/settings` `{emote_mode: !current}` | none | Read-then-write toggle. Glyph shows the new state. | l.2248 |
| 4 | `followers-chat` | `GET`, then `PATCH /helix/chat/settings` `{follower_mode: !current, follower_mode_duration}` | `followersChatDuration` (minutes: 0, 10, 30, 60, 1440, 10080, 43200, 129600) | Toggle. The duration is sent on every call, including when turning the mode off. | l.2281 |
| 5 | `play-ad` | `POST /helix/channels/commercial` `{broadcaster_id, length}` | `adDuration` (seconds, a list starting at 30, 60, 90) | Fire and forget. On failure it logs the **access token** to the console (`plugins/Twitch.js` l.410, 414). | l.2318 |
| 6 | `slow-chat` | `GET`, then `PATCH /helix/chat/settings` `{slow_mode: !current, slow_mode_wait_time}` | `slowChatDuration` (seconds, options start at 3, 5, 10; default 30) | Toggle, as for followers. | l.2329 |
| 7 | `stream-game-title` | `GET /helix/games?igdb_id=<selectedGameId>`, then `PATCH /helix/channels` `{game_id, title}` | `streamGameInfoTitle`, `selectedGameId` (an IGDB id) | The editor searches games through `GET https://api.igdb.com/v4/games?search=` with the Twitch token, which is a second host. If the game lookup finds nothing it still sends the title with `game_id: ""`, which clears the category. | l.2365 |
| 8 | `sub-chat` | `GET`, then `PATCH /helix/chat/settings` `{subscriber_mode: !current}` | none | Toggle. | l.2393 |
| 9 | `create-stream-marker` | `POST /helix/streams/markers` `{user_id, description}` | `desc` | Fails if the channel is not live. The response is not checked. | l.2426 |
| 10 | `create-clip` | `POST /helix/clips?broadcaster_id` | none | Stores the returned clip id in `sns.lastClipId`. Reads `resp.data` without a check, so an error reply (for example while offline) throws. | l.2437 |
| 11 | `open-last-clip` | none: opens `https://clips.twitch.tv/<lastClipId>/edit` in the browser through `ipc-open-browser` | none | Uses only the in-memory id from the last `create-clip`. The version that asked Helix for the clip is commented out. Does nothing before a first clip. | l.2452 |
| 12 | `shield-mode` | `GET`, then `PUT /helix/moderation/shield_mode` `{is_active: !current}` | none | Toggle. Reads `data[0].is_active` without a check. | l.2471 |

Five of the toggles (emote, followers, slow, subscriber, shield) read the state and then write the opposite. Two quick presses, or a change made in the Twitch UI between the read and the write, can leave the setting where the user did not want it.

## Design for OpenStreamHub

- **Do not reuse the official sign-in.** We have no client id of our own, and the official secret is not ours to use. The official refresh path needs a secret on the machine. A new Twitch application would be registered by the project, and the flow should be one that needs **no client secret**. Twitch documents a Device Code Grant Flow for public clients: a public client needs no client secret, can refresh a token without one, and is limited to this flow (checked on 24 November against Twitch's authentication docs through search summaries, not a full read of the live page). Refresh tokens are single-use and expire after 30 days of inactivity, and access tokens last 4 hours, so we must store the new refresh token after every refresh. A fixed localhost redirect on port 4040 would also be avoidable.
- **Tokens like the OBS password.** macOS Keychain, no `Display`, never in a profile, a log or a state dump. Never log a token, which the official `play-ad` does.
- **Real `state`/PKCE where a redirect is used.** The official constant `state` should not be copied.
- **Minimum scopes per action.** The official app asks for all eight at sign-in. Ours should list the scope each action needs and request only those the user's profile uses. Checked on 24 November against Twitch's docs (search summaries): `user:write:chat` for a chat message, `moderator:manage:chat_settings` for the chat modes, `moderator:manage:shield_mode`, `channel:edit:commercial` for ads, `channel:manage:broadcast` for the title and markers, `clips:edit` for clips. Still from memory: `moderator:manage:chat_messages` for clearing chat (the search only confirmed it for the optional message pin), and whether stream markers also need `channel:manage:broadcast` only.
- **Chat message over Helix, not IRC.** One short HTTPS call fits the one-shot model better than a long-lived IRC socket. Twitch's "Send Chat Message" endpoint is `POST /helix/chat/messages` with `broadcaster_id`, `sender_id` (must match the token's user) and `message` (up to 500 characters). A user token with `user:write:chat` is enough. Twitch's IRC migration guide maps the old `chat:edit` scope to it. Checked on 24 November through search summaries.
- **Set modes, do not toggle blindly.** Offer `on`, `off` and `toggle`, as the official audio and Discord actions do for mute. For toggle, say plainly that it is read-then-write.
- **Check results.** Every official call ignores the HTTP status. Ours should report a failed refresh, an offline channel (markers, ads) and a rate limit as an action error.
- **Clips.** Keep the last clip id for `open-last-clip`, and decide whether it survives a restart.
- **Game category.** Search through Helix `GET /search/categories?query=` instead of IGDB, so there is one host and one token. Twitch documents it as accepting an app or user token, with `first` (1-100, default 20) and `after` for paging, and returning the Twitch category id and name. That id is what `PATCH /channels` takes as `game_id`, so the official `igdb_id` lookup step goes away. Checked on 24 November through search summaries. Existing profiles hold IGDB ids, so they would need a one-off lookup.
- **Own channel only.** The official app uses the user's own id as both broadcaster and moderator. Acting on another channel as a moderator is out of scope.
- **Network posture.** This is the first integration that sends data off the machine (a chat message or a stream title is user text). It should be opt-in per profile, off by default, and say in the first-enable dialog which host it talks to (`id.twitch.tv`, `api.twitch.tv`).

**Implemented so far:** sign-in (device code grant with the user's own public-client Client ID) and the chat message action, see [Twitch chat message](../masterhub-actions.md#twitch-chat-message-twitch_chat_message). Tested against a mock transport only.

## Not verified

- Nothing here was run: no account, no token, no Helix call. All request shapes are read from the source.
- Whether the Vuex store holding the tokens is written to disk, and how, was not checked.
- The Twitch details in the design section were checked on 24 November through web search summaries, and then against the live pages (see "Live docs check" below). The Send Chat Message, Delete Chat Messages and Update Shield Mode pages were too long to read verbatim, so those three come from a summary.
- `open-last-clip` after a restart, and how the official app behaves when `refreshToken` fails, were not exercised.
- Native addons and the MasterCTRL worker were not inspected (as in the other notes).

## Live docs check (24 November 2026)

Read from the live pages on dev.twitch.tv (authentication: getting-tokens-oauth, refresh-tokens, validate-tokens; API reference: chat, moderation, ads, channels, streams, clips, search). Nothing was run against Twitch.

### Sign-in (device code grant)

- `POST https://id.twitch.tv/oauth2/device` with `client_id` and `scopes` (space-delimited; the parameter is `scopes`, plural). Returns `device_code`, `expires_in` (example 1800), `interval` (example 5), `user_code`, `verification_uri`. The page describes `interval` only as "time until another valid code can be requested"; it does not call it a polling interval or give a unit.
- `POST https://id.twitch.tv/oauth2/token` with `client_id`, `scopes`, `device_code` and `grant_type=urn:ietf:params:oauth:grant-type:device_code`. No `client_secret`. Returns `access_token`, `expires_in`, `refresh_token`, `scope` (array), `token_type`.
- Errors documented: `authorization_pending` and `invalid device code` (a device code is one-time use), both as 400. **Not documented:** `slow_down`, `access_denied`, `expired_token`, backoff rules. Our poller has to treat any other 4xx as a stop and be tested against the real service.
- Public clients need no secret and may refresh without one, but may only use this flow. Device-flow refresh tokens are one-time use and expire after 30 days of inactivity; access tokens last 4 hours. The refresh page words the public-client limit as 30 days after generation, so we should assume the stricter reading and ask for a new sign-in after 30 days.
- Refresh: `POST https://id.twitch.tv/oauth2/token`, form-encoded, `grant_type=refresh_token`, `client_id`, URL-encoded `refresh_token`. The response carries a new refresh token that must be stored at once. A failure is 400 or 401 (`Invalid refresh token`). Twitch advises refreshing on a 401, not by the clock.
- Validate: `GET https://id.twitch.tv/oauth2/validate`, `Authorization: OAuth <token>` (`Bearer` also works). Returns `client_id`, `scopes`, `expires_in`, `login`, `user_id`. Twitch says apps must validate at start and hourly. A 401 means invalid.

### Endpoints

| Action | Call | Scope | Success | Notes |
|---|---|---|---|---|
| Chat message | `POST /helix/chat/messages` (`broadcaster_id`, `sender_id`, `message` up to 500) | `user:write:chat` | 200 (`message_id`, `is_sent`, `drop_reason`) | A dropped message (slow mode, duplicate, emote-only) is a 200 with `is_sent` false; we must read it. 422 too long, 429 |
| Clear chat | `DELETE /helix/moderation/chat?broadcaster_id&moderator_id` (no `message_id` clears all) | `moderator:manage:chat_messages` | 204 | Scope confirmed |
| Chat modes | `PATCH /helix/chat/settings?broadcaster_id&moderator_id` | `moderator:manage:chat_settings` | 200 | Booleans `emote_mode`, `follower_mode`, `slow_mode`, `subscriber_mode`, `unique_chat_mode`; slow mode wait 3-120 s; follower duration 0-129600 min |
| Shield mode | `PUT /helix/moderation/shield_mode?broadcaster_id&moderator_id` (`is_active`) | `moderator:manage:shield_mode` | 200 | |
| Ad | `POST /helix/channels/commercial` (`broadcaster_id`, `length` s) | `channel:edit:commercial` | 200 (`retry_after`) | Partners and affiliates, live only; 400 when offline, 429 on cooldown (use `retry_after`); the length is capped to the channel's maximum (most: 180 s) |
| Title, category | `PATCH /helix/channels?broadcaster_id` (`title`, `game_id`) | `channel:manage:broadcast` | 204 | Title at most 140 characters, not empty; user token only |
| Marker | `POST /helix/streams/markers` (`user_id`, `description` up to 140) | `channel:manage:broadcast` | 200 | 404 when not live; none in the first seconds of a stream |
| Clip | `POST /helix/clips?broadcaster_id` (`title`, `duration` 5-60) | `clips:edit` | 202 (`id`, `edit_url`) | Asynchronous: if Get Clips has not returned it after 60 s, treat it as failed. 404 when not live. The page has no `has_delay` parameter, so the official action's delay option has no counterpart |
| Category search | `GET /helix/search/categories?query&first&after` | none (user or app token) | 200 (`id`, `name`, `box_art_url`) | |

Corrections to the design above: the 30-day limit is worded two ways (see Sign-in); the chat-clear scope is now confirmed; the stream-marker scope is `channel:manage:broadcast` (or `user:edit:broadcast`).

### Still open

- A general rate limit: each page points to the API Concepts "Rate Limits" section, which was not read.
- What Send Chat Message, Update Chat Settings and Modify Channel Information do when the channel is offline.
- The device-flow polling rules (see Sign-in), and the exact failure when a user denies the code.
- The Update Chat Settings request fields and the three summary-only pages were not read verbatim.
