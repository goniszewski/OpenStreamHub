# Discord IPC feasibility spike: one-hour manual protocol check on a real Mac

Date: 30 October 2026. Follow-up to [masterhub-discord-feasibility.md](masterhub-discord-feasibility.md), whose verdict rests on documentation only. This document is the exact spike that turns it into observation, plus what the branch `feat/discord-client` already ships toward it.

**Shipped on this branch (unwired):** `crates/cooltek-sdk-service/src/discord.rs` — a hand-written Discord local-IPC client over `std::os::unix::net::UnixStream` (no TLS, no async, no new dependency; same style as `obs.rs`), with `DiscordIpcClient::connect` (probes `${TMPDIR}/discord-ipc-0..9`), `handshake` (`{v:1, client_id}`), `authorize` (code + scopes), `authenticate` (access token), and typed commands `GET_VOICE_SETTINGS`, `SET_VOICE_SETTINGS`, `SELECT_VOICE_CHANNEL`, `SELECT_TEXT_CHANNEL`, `SET_USER_VOICE_SETTINGS`, `GET_GUILDS`, `GET_CHANNELS`, all returning `serde_json::Value` with per-call deadlines via socket read timeouts. Volumes are clamped to 0..=200 (`clamp_volume`). The client is deliberately shaped as **one long-lived connection** because Discord reverts voice settings when the controlling app disconnects and allows only one app to hold them at a time. 15 fake-server unit tests cover the framing, the handshake/authorize/command flow, ping/pong, nonce matching, and the error paths; `cargo test -p cooltek-sdk-service` passes (380 tests). Nothing calls it from `profile.rs`/`host/mod.rs` yet.

## The spike (one hour, on a Mac with Discord running)

### 0. Setup — throwaway Discord application (15 min)

1. Go to <https://discord.com/developers/applications>, **New Application**, name it e.g. `osh-spike-throwaway`. Delete it when done.
2. Note the **Application ID** (the RPC `client_id`).
3. OAuth2 → General: add a redirect URI, e.g. `http://localhost:8976/callback` (must match exactly what the authorize URL uses).
4. Check whether the portal offers a **tester/whitelist** list for the app. Discord's RPC page says unapproved apps are limited to "the game's list of testers", up to 50. Add your own Discord account if a list exists. If AUTHORIZE still refuses your own account, that is a finding, not a setup mistake — record the exact error.
5. Decide the client type: try **public client + PKCE** first (`code_challenge`/`code_verifier`, no `client_secret`). Only if PKCE is rejected for the token exchange, fall back to a confidential client and note that a secret would have to live in the Keychain (like the OBS password).

### 1. Run the probe script (30 min)

Save this as `discord_spike.py` somewhere outside the repo and run `python3 discord_spike.py <CLIENT_ID> <OAUTH_CODE>` on the Mac (stdlib only). To get `<OAUTH_CODE>`: open in a browser

```
https://discord.com/oauth2/authorize?client_id=<CLIENT_ID>&response_type=code&redirect_uri=http%3A%2F%2Flocalhost%3A8976%2Fcallback&scope=rpc%20rpc.voice.write&prompt=consent
```

approve as your own user, and copy the `code` parameter from the redirect URL (the page will fail to load; the URL bar still has it).

```python
import json, os, socket, struct, sys

TMP = os.environ.get("TMPDIR", "/tmp")
CLIENT_ID, CODE = sys.argv[1], sys.argv[2]

def find_socket():
    for i in range(10):
        p = os.path.join(TMP, f"discord-ipc-{i}")
        if os.path.exists(p):
            return p
    raise SystemExit("no discord-ipc-0..9 socket; is Discord running?")

def send(sock, opcode, payload):
    sock.sendall(struct.pack("<II", opcode, len(payload)) + payload)

def recv(sock):
    header = b""
    while len(header) < 8:
        chunk = sock.recv(8 - len(header))
        if not chunk:
            raise SystemExit("Discord closed the connection")
        header += chunk
    opcode, length = struct.unpack("<II", header)
    payload = b""
    while len(payload) < length:
        payload += sock.recv(length - len(payload))
    return opcode, payload

def cmd(sock, name, args, nonce):
    send(sock, 1, json.dumps({"cmd": name, "args": args, "nonce": nonce}).encode())
    while True:
        opcode, payload = recv(sock)
        if opcode == 3:            # PING -> PONG
            send(sock, 4, payload)
            continue
        if opcode == 2:
            raise SystemExit(f"CLOSE frame: {payload!r}")
        msg = json.loads(payload)
        if msg.get("nonce") != nonce:
            continue                # dispatch or foreign reply
        return msg

sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
sock.connect(find_socket())
sock.settimeout(10)

# 1. HANDSHAKE -> READY
send(sock, 0, json.dumps({"v": 1, "client_id": CLIENT_ID}).encode())
opcode, payload = recv(sock)
ready = json.loads(payload)
print("HANDSHAKE reply:", json.dumps(ready)[:200])
assert ready.get("evt") == "READY", ready

# 2. AUTHORIZE with the OAuth code, scopes rpc + rpc.voice.write
auth = cmd(sock, "AUTHORIZE",
           {"client_id": CLIENT_ID, "code": CODE, "scopes": ["rpc", "rpc.voice.write"]},
           "n1")
print("AUTHORIZE:", json.dumps(auth)[:300])
token = auth.get("data", {}).get("access_token")

# 3. SET_VOICE_SETTINGS while connected: mute + output volume 50
r = cmd(sock, "SET_VOICE_SETTINGS", {"mute": True, "deaf": False, "output": {"volume": 50}}, "n2")
print("SET_VOICE_SETTINGS:", json.dumps(r)[:200])
vs = cmd(sock, "GET_VOICE_SETTINGS", {}, "n3")
print("GET_VOICE_SETTINGS:", json.dumps(vs.get("data", {}))[:300])

# 4. Lists for the pickers
print("GET_GUILDS:", json.dumps(cmd(sock, "GET_GUILDS", {}, "n4").get("data"))[:300])
guild_id = (cmd(sock, "GET_GUILDS", {}, "n5").get("data") or [{}])[0].get("id")
print("GET_CHANNELS:", json.dumps(cmd(sock, "GET_CHANNELS", {"guild_id": guild_id}, "n6").get("data"))[:300])

# 5. SELECT_VOICE_CHANNEL with force, for a voice channel of that guild
chans = cmd(sock, "GET_CHANNELS", {"guild_id": guild_id}, "n7").get("data") or []
voice = next((c for c in chans if c.get("type") == 2), None)
if voice:
    print("SELECT_VOICE_CHANNEL:", json.dumps(cmd(sock, "SELECT_VOICE_CHANNEL", {"channel_id": voice["id"], "force": True}, "n8"))[:200])

# 6. Revert-on-disconnect check: read settings on a SECOND connection after closing the first
sock.close()
sock2 = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
sock2.connect(find_socket())
sock2.settimeout(10)
send(sock2, 0, json.dumps({"v": 1, "client_id": CLIENT_ID}).encode())
recv(sock2)
if token:
    cmd(sock2, "AUTHENTICATE", {"access_token": token}, "m1")
vs2 = cmd(sock2, "GET_VOICE_SETTINGS", {}, "m2")
print("after reconnect, GET_VOICE_SETTINGS:", json.dumps(vs2.get("data", {}))[:300])

# 7. One-app-at-a-time: hold sock2 authorized, open sock3 and try to set volume
sock3 = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
sock3.connect(find_socket())
sock3.settimeout(10)
send(sock3, 0, json.dumps({"v": 1, "client_id": CLIENT_ID}).encode())
recv(sock3)
if token:
    cmd(sock3, "AUTHENTICATE", {"access_token": token}, "k1")
r = cmd(sock3, "SET_VOICE_SETTINGS", {"output": {"volume": 80}}, "k2")
print("second connection SET_VOICE_SETTINGS:", json.dumps(r)[:200])
```

Also answer **"is `client_secret` needed?"** outside IPC, once: `curl -X POST https://discord.com/api/v10/oauth2/token -d client_id=<ID> -d grant_type=authorization_code -d code=<CODE> -d redirect_uri=http%3A%2F%2Flocalhost%3A8976%2Fcallback` **without** `client_secret` (PKCE public client) vs with it. Record which succeeds.

### 2. Checklist and pass/fail criteria (15 min)

Time-boxed to one hour. Record each item as PASS / FAIL / N-A with the observed reply.

| # | Check | PASS criterion |
| --- | --- | --- |
| P1 | HANDSHAKE with the throwaway app's client id | `DISPATCH`/`READY` reply |
| P2 | AUTHORIZE with scopes `rpc rpc.voice.write` for your own (tester) account | reply `data.access_token` present; **no `client_secret` needed** (PKCE works), or a secret is avoidable another way |
| P3 | Tester policy | your own account can authorize the unapproved app (as owner or listed tester, up to 50). If even the owner is refused with an approval error, that is a FAIL for bring-your-own-app as documented |
| P4 | `SET_VOICE_SETTINGS` effect | `GET_VOICE_SETTINGS` on the same connection shows the new `mute`/`output.volume`; visible in Discord's UI |
| P5 | Revert on disconnect | after closing the socket and reconnecting, the setting is back to its previous value (confirms the long-lived-connection requirement; if it does *not* revert, note it — the design constraint disappears) |
| P6 | One app at a time | while connection A is authorized, connection B's `SET_VOICE_SETTINGS` fails or has no effect |
| P7 | Pickers | `GET_GUILDS` and `GET_CHANNELS` return usable id/name lists (unapproved app: ≤ 10 guilds, ≤ 10 channels is expected and acceptable) |
| P8 | `SELECT_VOICE_CHANNEL {channel_id, force:true}` for your own user | you land in the voice channel (Discord intends `force` only for users who approved being moved) |
| P9 | Volume bounds | `SET_VOICE_SETTINGS {output:{volume:250}}` is rejected or clamped by Discord to 200 — either way our 0..=200 clamp matches |

**Verdict rule:** proceed with **option 1, bring-your-own-app** (user registers their own Discord application, adds themselves as tester, enters the client id in settings; no app id or secret shipped by us; PKCE preferred so no secret is stored) **only if P1–P4 and P7–P8 all PASS**. P5 and P6 are design confirmations: they must be *observed* (expected: revert happens, second app loses), and the integration must keep one long-lived connection owned by the service. If P2 or P3 FAIL — RPC stays closed to unapproved apps, or a client secret is unavoidable — **do not build**; fall back to option 4 (Discord keybinds / preset packs) per the feasibility doc. Option 2 (ship one OpenStreamHub app) remains out of scope until Discord approves it.

## The 9 official actions and the RPC call each maps to

From the feasibility doc's table of the official app's executor (`App.vue`); the shipped client's const command names are in `discord.rs`.

| Official action | RPC call(s) | Quirks to encode |
| --- | --- | --- |
| `discord-mute` | `GET_VOICE_SETTINGS`, then `SET_VOICE_SETTINGS {mute, deaf:false}` | Modes toggle/mute/unmute; the official app also sets `deaf:false`, so muting un-deafens — a future integration should not copy that |
| `discord-deafen` | `GET_VOICE_SETTINGS`, then `SET_VOICE_SETTINGS` | Deaf sets `mute:true, deaf:true`; un-deafen sets both false (also un-mutes) |
| `discord-voice-channel` | `SELECT_VOICE_CHANNEL {channel_id, force:true}` | Channel id from the profile; `force` is meant only for users who approved being moved |
| `discord-text-channel` | `SELECT_TEXT_CHANNEL {channel_id}` | Id from the profile |
| `discord-set-audio-device` | `SET_VOICE_SETTINGS {input.device, output.device}` | Device ids from the user's machine |
| `discord-voice-input-mode` | `SET_VOICE_SETTINGS {mode.type}` | `VOICE_ACTIVITY` or `PUSH_TO_TALK` |
| `discord-user-volume-control` | `SET_USER_VOICE_SETTINGS {user_id, volume, mute, pan}` | Per-user volume/mute, user id from the profile; volume clamped 0..200 |
| `discord-output-volume-control` | `SET_VOICE_SETTINGS {output.volume}` | Clamped 0..200; also used by knob, roller and dial |
| `discord-input-volume-control` | `SET_VOICE_SETTINGS {input.volume}` | Clamped 0..200 |

Eight of nine are `SET_VOICE_SETTINGS` or `SELECT_*` calls; no per-command scope is documented, but the official app requests `rpc` and `rpc.voice.write`, which is what the spike above asks for. All of them only stick while the connection stays open — the single largest design finding of the feasibility analysis.
