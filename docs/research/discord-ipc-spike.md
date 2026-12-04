# Discord IPC feasibility spike: one-hour manual protocol check on a real Mac

Date: 28 November 2026. Follow-up to [masterhub-discord-feasibility.md](masterhub-discord-feasibility.md), whose verdict rests on static reading only. Protocol facts below were re-checked against Discord's public RPC page (docs.discord.com/developers/topics/rpc) on the same date. This document is the exact spike that turns the analysis into observation, plus what branch `feat/discord-client` already ships toward it.

**Shipped on this branch (unwired):** `crates/cooltek-sdk-service/src/discord.rs` — a hand-written Discord local-IPC client over `std::os::unix::net::UnixStream` (no TLS, no async, no new dependency; same style as `obs.rs`), with `DiscordIpcClient::connect` (probes `discord-ipc-0..9` in the first of `XDG_RUNTIME_DIR`/`TMPDIR`/`TMP`/`TEMP`, Discord's documented resolution order, else `/tmp`), `handshake` (`{v:1, client_id}`), `authorize` (with or without a `code`), `authenticate` (access token), and typed commands `GET_VOICE_SETTINGS`, `SET_VOICE_SETTINGS`, `SELECT_VOICE_CHANNEL`, `SELECT_TEXT_CHANNEL`, `SET_USER_VOICE_SETTINGS`, `GET_GUILDS`, `GET_CHANNELS`, all returning `serde_json::Value` with per-call deadlines via socket read timeouts. Volumes are clamped to Discord's documented ranges: output device and per-user 0..=200, input device 0..=100; pan per side 0..=1. The client is deliberately shaped as **one long-lived connection**: Discord's docs state that only a single app may modify voice settings over RPC at a time and that "settings reset to what they were before being changed after the controlling app disconnects". 16 fake-server unit tests cover the framing, the handshake/authorize/command flow, ping/pong, nonce matching, and the error paths; `cargo test -p cooltek-sdk-service` passes (381 tests). Nothing calls it from `profile.rs`/`host/mod.rs` yet.

## The spike (one hour, on a Mac with Discord running)

### 0. Setup — throwaway Discord application (15 min)

1. Go to <https://discord.com/developers/applications>, **New Application**, name it e.g. `osh-spike-throwaway`. Delete it when done.
2. Note the **Application ID** (the RPC `client_id`).
3. OAuth2 → General: add a redirect URI, e.g. `http://localhost:8976/callback` (only needed if you drive the OAuth flow through a browser; the in-app modal flow of AUTHORIZE does not need one).
4. Check whether the portal offers a **tester/whitelist** list for the app. Discord's RPC page: "We currently do not allow access to RPC for unapproved apps without being on the game's list of testers. We grant 50 testing spots." Add your own Discord account if a list exists. If AUTHORIZE still refuses your own account, record the exact error — that is a finding, not a setup mistake.
5. Decide the client type: try **public client + PKCE** first (no `client_secret`). Only if the token exchange rejects PKCE, fall back to a confidential client and note that a secret would have to live in the Keychain (like the OBS password).

### 1. Run the probe script (30 min)

Save this as `discord_spike.py` somewhere outside the repo and run `python3 discord_spike.py <CLIENT_ID> [ACCESS_TOKEN]` on the Mac (stdlib only). The documented AUTHORIZE flow needs no browser: Discord pops an in-app modal asking you to authorize the app and returns a `code` in the reply, which you then exchange yourself:

```
curl -X POST https://discord.com/api/v10/oauth2/token \
  -d client_id=<CLIENT_ID> -d grant_type=authorization_code -d code=<CODE> \
  -d redirect_uri=http%3A%2F%2Flocalhost%3A8976%2Fcallback        # without client_secret (PKCE public client)
# vs. with -d client_secret=<SECRET>                               # confidential client
```

Record which form succeeds — that answers "is `client_secret` needed?". Pass the resulting access token as the optional second argument to continue the script into AUTHENTICATE and the voice commands. (The legacy alternative — browser authorize URL `https://discord.com/oauth2/authorize?client_id=<ID>&response_type=code&redirect_uri=...&scope=rpc%20rpc.voice.write&prompt=consent`, copy `code` from the redirect — is what the shipped Rust client's `authorize(Some(code), ...)` sends inline.)

```python
import json, os, socket, struct, sys

CLIENT_ID = sys.argv[1]
TOKEN = sys.argv[2] if len(sys.argv) > 2 else None

def find_socket():
    # Discord's documented IPC prefix order on Linux/macOS.
    for var in ("XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"):
        d = os.environ.get(var)
        if d:
            for i in range(10):
                p = os.path.join(d, f"discord-ipc-{i}")
                if os.path.exists(p):
                    return p
    for i in range(10):
        p = f"/tmp/discord-ipc-{i}"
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

# 2. AUTHORIZE (documented flow: client_id + scopes, no code; in-app modal)
auth = cmd(sock, "AUTHORIZE", {"client_id": CLIENT_ID, "scopes": ["rpc", "rpc.voice.write"]}, "n1")
print("AUTHORIZE:", json.dumps(auth)[:300])
code = auth.get("data", {}).get("code")
if code:
    print("got a code to exchange at /api/oauth2/token (see curl above)")

if TOKEN:
    r = cmd(sock, "AUTHENTICATE", {"access_token": TOKEN}, "n2")
    print("AUTHENTICATE:", json.dumps(r)[:200])

    # 3. SET_VOICE_SETTINGS while connected: mute + output volume 50
    r = cmd(sock, "SET_VOICE_SETTINGS", {"mute": True, "deaf": False, "output": {"volume": 50}}, "n3")
    print("SET_VOICE_SETTINGS:", json.dumps(r)[:200])
    vs = cmd(sock, "GET_VOICE_SETTINGS", {}, "n4")
    print("GET_VOICE_SETTINGS:", json.dumps(vs.get("data", {}))[:300])

    # 4. Lists for the pickers (data is {"guilds": [...]}, {"channels": [...]})
    guilds = cmd(sock, "GET_GUILDS", {}, "n5").get("data", {}).get("guilds", [])
    print("GET_GUILDS:", json.dumps(guilds)[:300])
    guild_id = guilds[0]["id"] if guilds else None
    chans = cmd(sock, "GET_CHANNELS", {"guild_id": guild_id}, "n6").get("data", {}).get("channels", [])
    print("GET_CHANNELS:", json.dumps(chans)[:300])

    # 5. SELECT_VOICE_CHANNEL with force, on a voice channel of that guild
    voice = next((c for c in chans if c.get("type") == 2), None)
    if voice:
        r = cmd(sock, "SELECT_VOICE_CHANNEL", {"channel_id": voice["id"], "force": True}, "n7")
        print("SELECT_VOICE_CHANNEL:", json.dumps(r)[:200])

    # 6. Revert-on-disconnect: close, reconnect, re-authenticate, re-read
    sock.close()
    sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    sock.connect(find_socket())
    sock.settimeout(10)
    send(sock, 0, json.dumps({"v": 1, "client_id": CLIENT_ID}).encode())
    recv(sock)
    cmd(sock, "AUTHENTICATE", {"access_token": TOKEN}, "m1")
    vs2 = cmd(sock, "GET_VOICE_SETTINGS", {}, "m2")
    print("after reconnect, GET_VOICE_SETTINGS:", json.dumps(vs2.get("data", {}))[:300])

    # 7. One app at a time: hold this connection, open another, try to set
    sock2 = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    sock2.connect(find_socket())
    sock2.settimeout(10)
    send(sock2, 0, json.dumps({"v": 1, "client_id": CLIENT_ID}).encode())
    recv(sock2)
    cmd(sock2, "AUTHENTICATE", {"access_token": TOKEN}, "k1")
    r = cmd(sock2, "SET_VOICE_SETTINGS", {"output": {"volume": 80}}, "k2")
    print("second connection SET_VOICE_SETTINGS:", json.dumps(r)[:200])
```

### 2. Checklist and pass/fail criteria (15 min)

Time-boxed to one hour. Record each item as PASS / FAIL / N-A with the observed reply.

| # | Check | PASS criterion |
| --- | --- | --- |
| P1 | HANDSHAKE with the throwaway app's client id | `DISPATCH`/`READY` reply |
| P2 | AUTHORIZE with scopes `rpc rpc.voice.write` for your own (tester) account | reply `data` contains a `code` (in-app modal flow) or `access_token` (legacy code form); and the REST exchange succeeds **without `client_secret`** (PKCE public client), or a secret is avoidable another way |
| P3 | Tester policy | your own account can authorize the unapproved app (as owner or one of the 50 tester spots). If even the owner is refused with an approval error, that is a FAIL for bring-your-own-app as documented |
| P4 | `SET_VOICE_SETTINGS` effect | `GET_VOICE_SETTINGS` on the same connection shows the new `mute`/`output.volume`; visible in Discord's UI |
| P5 | Revert on disconnect | after closing the socket and reconnecting, the setting is back to its previous value (confirms the long-lived-connection requirement; if it does *not* revert, note it — the design constraint disappears) |
| P6 | One app at a time | while connection A is authenticated, connection B's `SET_VOICE_SETTINGS` fails or has no effect (docs: single modifier at a time) |
| P7 | Pickers | `GET_GUILDS` returns `{"guilds": [...]}` and `GET_CHANNELS` returns `{"channels": [...]}` with usable id/name entries (unapproved app: limited guild/channel counts are expected and acceptable) |
| P8 | `SELECT_VOICE_CHANNEL {channel_id, force:true}` for your own user | you land in the voice channel (docs: `force` should only be used when the user is already in a voice channel and approved being moved; otherwise error 5003) |
| P9 | Volume bounds | docs: output device volume 0..=200, input device volume 0..=100, per-user volume 0..=200, pan 0..=1 per side. Probe `SET_VOICE_SETTINGS {"output":{"volume":250}}` and `{"input":{"volume":150}}` — rejected or clamped to those maxima (the shipped client clamps to exactly these ranges; note the official MasterHUB app clamps both device volumes to 0..=200) |
| P10 | Error surface | calling a command before AUTHENTICATE answers error `4006`; Discord's error `message` text is never needed by us (the client shows only the numeric code) |

**Verdict rule:** proceed with **option 1, bring-your-own-app** (user registers their own Discord application, adds themselves as a tester, enters the client id in settings; no app id or secret shipped by us; PKCE preferred so no secret is stored) **only if P1–P4 and P7–P8 all PASS**. P5, P6, P9, P10 are design confirmations: they must be *observed* (expected: revert happens, second app loses, ranges as documented), and the integration must keep one long-lived connection owned by the service. If P2 or P3 FAIL — RPC stays closed to unapproved apps, or a client secret is unavoidable — **do not build**; fall back to option 4 (Discord keybinds / preset packs) per the feasibility doc. Option 2 (ship one OpenStreamHub app) remains out of scope until Discord approves it.

## The 9 official actions and the RPC call each maps to

From the feasibility doc's table of the official app's executor (`App.vue`); the shipped client's const command names are in `discord.rs`.

| Official action | RPC call(s) | Quirks to encode |
| --- | --- | --- |
| `discord-mute` | `GET_VOICE_SETTINGS`, then `SET_VOICE_SETTINGS {mute, deaf:false}` | Modes toggle/mute/unmute; the official app also sets `deaf:false`, so muting un-deafens — a future integration should not copy that |
| `discord-deafen` | `GET_VOICE_SETTINGS`, then `SET_VOICE_SETTINGS` | Deaf sets `mute:true, deaf:true`; un-deafen sets both false (also un-mutes) |
| `discord-voice-channel` | `SELECT_VOICE_CHANNEL {channel_id, force:true}` | Channel id from the profile; docs: `force` only when the user already in a voice channel approved being moved (else error 5003) |
| `discord-text-channel` | `SELECT_TEXT_CHANNEL {channel_id}` | Id from the profile |
| `discord-set-audio-device` | `SET_VOICE_SETTINGS {input.device_id, output.device_id}` | Device ids from the user's machine (`available_devices` in `GET_VOICE_SETTINGS`) |
| `discord-voice-input-mode` | `SET_VOICE_SETTINGS {mode.type}` | `VOICE_ACTIVITY` or `PUSH_TO_TALK` |
| `discord-user-volume-control` | `SET_USER_VOICE_SETTINGS {user_id, volume, mute, pan}` | Per-user volume clamped 0..=200, pan is `{"left","right"}` 0..=1 per side, user id from the profile |
| `discord-output-volume-control` | `SET_VOICE_SETTINGS {output.volume}` | Clamped 0..=200; also used by knob, roller and dial |
| `discord-input-volume-control` | `SET_VOICE_SETTINGS {input.volume}` | Clamped 0..=100 per the RPC docs (official app clamps 0..=200) |

Eight of nine are `SET_VOICE_SETTINGS` or `SELECT_*` calls; Discord's page lists no per-command scope for them, but the official app requests `rpc` and `rpc.voice.write`, which is what the spike above asks for. All of them only stick while the connection stays open — the single largest design finding of the feasibility analysis.
