//! Discord local IPC RPC client — a feasibility spike, deliberately **unwired**:
//! nothing in `profile.rs` or `host/mod.rs` calls this yet.
//!
//! Discord's desktop client exposes a local RPC server on a unix socket,
//! `discord-ipc-{0..9}` in the first of `XDG_RUNTIME_DIR`, `TMPDIR`, `TMP`,
//! `TEMP` that is set (Discord's documented resolution order on Linux/macOS),
//! falling back to `/tmp`. Every frame is 8 bytes of header — little-endian
//! `u32` opcode, little-endian `u32` payload length — followed by a UTF-8 JSON
//! payload. There is no TLS and no async runtime here: like [`crate::obs`],
//! the framing is hand-written over a plain [`UnixStream`], with per-call
//! deadlines enforced through socket read/write timeouts.
//!
//! The flow is: [`OP_HANDSHAKE`] with `{"v":1,"client_id":...}`, answered by a
//! `DISPATCH`/`READY` frame; then [`CMD_AUTHORIZE`] with `client_id` and
//! `scopes` (Discord shows an in-app modal and returns an OAuth2 `code` in the
//! reply `data`, to be exchanged at `https://discord.com/api/oauth2/token` —
//! that remote exchange is out of scope for this module), or with a `code`
//! already in hand; then [`CMD_AUTHENTICATE`] with the resulting access token;
//! then commands such as [`CMD_GET_VOICE_SETTINGS`] and
//! [`CMD_SET_VOICE_SETTINGS`], each a [`OP_FRAME`] with a `cmd`, `args` and a
//! `nonce` that the reply echoes.
//!
//! # Two design quirks this client is built around
//!
//! - **Only one app may hold voice settings at a time, and the settings revert
//!   when the controlling app disconnects.** Discord's RPC docs: "we only
//!   support a single modifier of voice settings at a time over RPC … Settings
//!   reset to what they were before being changed after the controlling app
//!   disconnects." A second app connected concurrently loses the ability to
//!   change them, and a key press that changes mute is reverted as soon as our
//!   connection closes. The OBS/Streamlabs model of one short connection per
//!   action therefore does **not** work for Discord: a future integration must
//!   keep one long-lived, authenticated connection for the life of the service.
//!   This client is shaped for that — [`DiscordIpcClient::connect`] opens the
//!   socket once and every command method reuses it — but it is not wired into
//!   action dispatch yet.
//! - **Volumes are clamped to Discord's documented ranges**: the output device
//!   volume and the per-user volume to 0..=[`MAX_VOLUME`] (200 %), the input
//!   device volume to 0..=[`MAX_INPUT_VOLUME`] (100 %). See [`clamp_volume`].
//!   (The official MasterHUB app clamps both device volumes to 0..=200; the
//!   RPC docs cap the input volume at 100.)
//!
//! # Security properties
//!
//! - **Local socket only.** The client dials unix socket files under `TMPDIR`;
//!   it never opens a network connection. The only remote call in the whole
//!   Discord feature (the OAuth2 code exchange) is out of scope for this
//!   module.
//! - **Secrets never leave memory and never reach an error.** The OAuth code
//!   and the access token are sent only as JSON string values built by
//!   `serde_json`, never formatted into an error. Discord's own error `message`
//!   text is likewise never shown (it can echo request data); errors carry
//!   only the numeric RPC error code plus a fixed reason.
//! - **Bounded input.** A frame payload is at most [`MAX_FRAME_BYTES`]; every
//!   call is bounded by one deadline (at most [`DEFAULT_TIMEOUT`], shortened by
//!   [`DiscordIpcClient::with_timeout`]). Server pings are answered, dispatches
//!   with a foreign nonce are skipped, and anything else unexpected is an error.

use serde_json::{Value, json};
use std::{
    fmt,
    io::{ErrorKind, Read, Write},
    net::Shutdown,
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// Opcode of the opening handshake frame: `{"v":1,"client_id":...}`.
pub const OP_HANDSHAKE: u32 = 0;
/// Opcode of a normal JSON frame: commands, dispatches, command replies, errors.
pub const OP_FRAME: u32 = 1;
/// Opcode telling the peer the connection is closing.
pub const OP_CLOSE: u32 = 2;
/// Opcode of a ping; the peer must answer with [`OP_PONG`] and the same payload.
pub const OP_PING: u32 = 3;
/// Opcode of a pong, the answer to [`OP_PING`].
pub const OP_PONG: u32 = 4;

/// Command: authorize the app with `client_id` + `scopes`; the reply `data`
/// holds an OAuth2 `code` (or, in the legacy form, an `access_token` when a
/// `code` was sent in the args).
pub const CMD_AUTHORIZE: &str = "AUTHORIZE";
/// Command: log in with an access token obtained over REST.
pub const CMD_AUTHENTICATE: &str = "AUTHENTICATE";
/// Command: read the current voice settings.
pub const CMD_GET_VOICE_SETTINGS: &str = "GET_VOICE_SETTINGS";
/// Command: change voice settings (mute, deaf, volumes, devices, input mode).
pub const CMD_SET_VOICE_SETTINGS: &str = "SET_VOICE_SETTINGS";
/// Command: join (or move to) a voice channel.
pub const CMD_SELECT_VOICE_CHANNEL: &str = "SELECT_VOICE_CHANNEL";
/// Command: open a text channel in the client.
pub const CMD_SELECT_TEXT_CHANNEL: &str = "SELECT_TEXT_CHANNEL";
/// Command: change one user's per-user volume/mute.
pub const CMD_SET_USER_VOICE_SETTINGS: &str = "SET_USER_VOICE_SETTINGS";
/// Command: list the user's guilds (for the editor pickers).
pub const CMD_GET_GUILDS: &str = "GET_GUILDS";
/// Command: list a guild's channels.
pub const CMD_GET_CHANNELS: &str = "GET_CHANNELS";

/// RPC protocol version sent in the handshake.
pub const RPC_VERSION: u32 = 1;
/// How many `discord-ipc-{n}` sockets Discord creates; probed `0..=9`.
pub const IPC_SOCKET_COUNT: u32 = 10;
/// Default deadline of one call (connect, handshake, one command and its reply).
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);
/// Largest frame payload accepted from Discord (`GET_GUILDS` can be big).
pub const MAX_FRAME_BYTES: usize = 1024 * 1024;
/// Lowest volume Discord accepts, in percent.
pub const MIN_VOLUME: u32 = 0;
/// Highest volume Discord accepts for the output device and per-user volumes,
/// in percent (200 %).
pub const MAX_VOLUME: u32 = 200;
/// Highest input device volume Discord accepts, in percent (the RPC docs cap
/// the input volume at 100, below the output's 200).
pub const MAX_INPUT_VOLUME: u32 = 100;
/// Pan is clamped to 0.0..=[`MAX_PAN`] per side.
pub const MAX_PAN: f64 = 1.0;
/// Largest accepted snowflake id (client, guild, channel, user), in UTF-8 bytes.
pub const MAX_ID_BYTES: usize = 32;
/// Largest accepted OAuth code or access token, in UTF-8 bytes.
pub const MAX_SECRET_BYTES: usize = 512;
/// Largest accepted OAuth scope name, in UTF-8 bytes.
pub const MAX_SCOPE_BYTES: usize = 64;

/// Read/write timeout slice, so a deadline is noticed while blocked on Discord.
const POLL: Duration = Duration::from_millis(50);
/// Frames skipped while waiting for one reply (pings, dispatches, foreign nonces).
const MAX_SKIPPED_FRAMES: usize = 16;

/// A Discord volume in percent, held between [`MIN_VOLUME`] and [`MAX_VOLUME`]
/// (output device and per-user volume).
pub fn clamp_volume(volume: u32) -> u32 {
    volume.clamp(MIN_VOLUME, MAX_VOLUME)
}

/// An input device volume in percent, held between [`MIN_VOLUME`] and
/// [`MAX_INPUT_VOLUME`].
pub fn clamp_input_volume(volume: u32) -> u32 {
    volume.clamp(MIN_VOLUME, MAX_INPUT_VOLUME)
}

/// One side of a stereo pan, held between 0.0 and [`MAX_PAN`].
pub fn clamp_pan(pan: f64) -> f64 {
    pan.clamp(0.0, MAX_PAN)
}

/// The candidate socket paths of the running Discord client, in probe order:
/// `discord-ipc-0` .. `discord-ipc-9` in the first of `XDG_RUNTIME_DIR`,
/// `TMPDIR`, `TMP`, `TEMP` that is set and absolute (Discord's documented
/// resolution order on Linux/macOS), or `/tmp` when none is.
pub fn socket_paths() -> Vec<PathBuf> {
    socket_paths_in(&ipc_dir())
}

/// The candidate socket paths inside one directory, `discord-ipc-0` ..
/// `discord-ipc-9`.
pub fn socket_paths_in(dir: &Path) -> Vec<PathBuf> {
    (0..IPC_SOCKET_COUNT)
        .map(|index| dir.join(format!("discord-ipc-{index}")))
        .collect()
}

/// Discord's IPC prefix directory: the first of `XDG_RUNTIME_DIR`, `TMPDIR`,
/// `TMP`, `TEMP` that is set and absolute, else `/tmp`.
fn ipc_dir() -> PathBuf {
    ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"]
        .iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .find(|dir| dir.is_absolute())
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}

/// A Discord snowflake id (client, guild, channel, user): 1..=[`MAX_ID_BYTES`]
/// decimal digits, nothing else.
fn validate_id(kind: &str, id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > MAX_ID_BYTES || !id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!(
            "a Discord {kind} must be 1 to {MAX_ID_BYTES} decimal digits"
        ));
    }
    Ok(())
}

/// The OAuth2 code of an [`CMD_AUTHORIZE`] call: nonempty, bounded, no control
/// characters. Validated only; never included in an error.
fn validate_code(code: &str) -> Result<(), String> {
    validate_secret("OAuth code", code)
}

/// An access token of an [`CMD_AUTHENTICATE`] call. Validated only; never
/// included in an error.
fn validate_token(token: &str) -> Result<(), String> {
    validate_secret("access token", token)
}

fn validate_secret(kind: &str, secret: &str) -> Result<(), String> {
    if secret.is_empty() || secret.len() > MAX_SECRET_BYTES || secret.chars().any(char::is_control)
    {
        return Err(format!(
            "the {kind} must be nonempty, at most {MAX_SECRET_BYTES} bytes, without control characters"
        ));
    }
    Ok(())
}

/// An OAuth scope such as `rpc` or `rpc.voice.write`.
fn validate_scope(scope: &str) -> Result<(), String> {
    if scope.is_empty()
        || scope.len() > MAX_SCOPE_BYTES
        || !scope
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.')
    {
        return Err(format!(
            "an OAuth scope must be 1 to {MAX_SCOPE_BYTES} ASCII letters, digits or dots"
        ));
    }
    Ok(())
}

/// One long-lived connection to the running Discord client's local IPC socket.
///
/// Unlike [`crate::obs::ObsClient`] (one connection per action), this client is
/// meant to stay open: **Discord reverts voice settings when the app that set
/// them disconnects, and only one app at a time may hold them**, so a future
/// integration must keep one authenticated connection for the life of the
/// service. `connect` opens the socket once; `handshake`, `authorize`/
/// `authenticate` and every command method reuse it, each bounded by its own
/// deadline.
pub struct DiscordIpcClient {
    stream: UnixStream,
    path: PathBuf,
    buffer: Vec<u8>,
    timeout: Duration,
    nonce: u64,
    client_id: Option<String>,
}

impl DiscordIpcClient {
    /// Connects to the first present `discord-ipc-{0..9}` socket in Discord's
    /// IPC prefix directory (see [`socket_paths`]). Fails when Discord is not
    /// running (no socket accepts).
    pub fn connect() -> Result<Self, String> {
        Self::connect_in(&ipc_dir())
    }

    /// Connects to one specific socket path. Used by `connect` for each
    /// candidate, and by tests for a fake server's socket. A unix socket
    /// connect fails immediately (no such file, or the peer's backlog full),
    /// so no connect timeout is needed.
    pub fn connect_path(path: impl AsRef<Path>) -> Result<Self, String> {
        let path = path.as_ref().to_path_buf();
        let stream = UnixStream::connect(&path)
            .map_err(|error| format!("could not connect to {} ({error})", path.display()))?;
        Ok(Self {
            stream,
            path,
            buffer: Vec::new(),
            timeout: DEFAULT_TIMEOUT,
            nonce: 0,
            client_id: None,
        })
    }

    /// Probes `discord-ipc-0..=9` inside `dir` in order.
    fn connect_in(dir: &Path) -> Result<Self, String> {
        let mut last = String::new();
        for path in socket_paths_in(dir) {
            match Self::connect_path(&path) {
                Ok(client) => return Ok(client),
                Err(error) => last = error,
            }
        }
        Err(format!(
            "no Discord IPC socket (discord-ipc-0..=9) in {}; is Discord running? ({last})",
            dir.display()
        ))
    }

    /// Shortens the per-call deadline; it never exceeds [`DEFAULT_TIMEOUT`].
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout.min(DEFAULT_TIMEOUT);
        self
    }

    /// The socket this client is connected to.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Sends the handshake (`{"v":1,"client_id":...}`) and waits for Discord's
    /// `DISPATCH`/`READY`. Returns the READY `data`. The client id is a Discord
    /// application snowflake and is remembered for [`DiscordIpcClient::authorize`].
    pub fn handshake(&mut self, client_id: &str) -> Result<Value, String> {
        validate_id("client id", client_id)?;
        if self.client_id.is_some() {
            return Err("the handshake was already sent on this connection".into());
        }
        let deadline = Instant::now() + self.timeout;
        let payload = serde_json::to_vec(&json!({"v": RPC_VERSION, "client_id": client_id}))
            .map_err(|_| "could not encode the Discord handshake".to_string())?;
        self.send_frame(OP_HANDSHAKE, &payload, deadline)?;
        let message = self.recv(deadline, None, "the handshake")?;
        if message.get("cmd").and_then(Value::as_str) != Some("DISPATCH")
            || message.get("evt").and_then(Value::as_str) != Some("READY")
        {
            return Err("Discord did not answer the handshake with READY".into());
        }
        self.client_id = Some(client_id.to_owned());
        Ok(message.get("data").cloned().unwrap_or(Value::Null))
    }

    /// `AUTHORIZE` with `client_id` and `scopes`. With `code: None` — the
    /// documented flow — Discord pops an in-app modal asking the user to
    /// authorize the app and returns an OAuth2 `code` in the reply `data`, to
    /// be exchanged at `https://discord.com/api/oauth2/token` (that remote
    /// exchange, and whether it needs a `client_secret` or works with PKCE, is
    /// out of scope here) before [`DiscordIpcClient::authenticate`]. With
    /// `Some(code)` the legacy form sends the code in the args directly.
    /// Returns the reply `data`. The code is never part of an error.
    pub fn authorize(&mut self, code: Option<&str>, scopes: &[&str]) -> Result<Value, String> {
        let client_id = self
            .client_id
            .clone()
            .ok_or("call handshake before authorize")?;
        let mut args = json!({"client_id": client_id, "scopes": scopes});
        if let Some(code) = code {
            validate_code(code)?;
            args["code"] = json!(code);
        }
        if scopes.is_empty() {
            return Err("authorize needs at least one scope".into());
        }
        for scope in scopes {
            validate_scope(scope)?;
        }
        self.command(CMD_AUTHORIZE, args)
    }

    /// Logs in with an access token obtained over REST (`AUTHENTICATE`).
    /// Returns the reply `data` (the user). The token is never part of an error.
    pub fn authenticate(&mut self, access_token: &str) -> Result<Value, String> {
        validate_token(access_token)?;
        self.command(CMD_AUTHENTICATE, json!({"access_token": access_token}))
    }

    /// Sends one command (`cmd` with `args`) as a [`OP_FRAME`] with a fresh
    /// `nonce` and returns the reply `data`. Dispatches and pings that arrive
    /// first are skipped; an `ERROR` reply becomes an error with the numeric
    /// code only. Requires [`DiscordIpcClient::handshake`] first.
    pub fn command(&mut self, cmd: &str, args: Value) -> Result<Value, String> {
        if self.client_id.is_none() {
            return Err(format!("call handshake before sending {cmd}"));
        }
        self.nonce += 1;
        let nonce = format!("osh-discord-{}", self.nonce);
        let deadline = Instant::now() + self.timeout;
        let payload = serde_json::to_vec(&json!({"cmd": cmd, "args": args, "nonce": nonce}))
            .map_err(|_| "could not encode the Discord command".to_string())?;
        self.send_frame(OP_FRAME, &payload, deadline)?;
        let reply = self.recv(deadline, Some(&nonce), cmd)?;
        if reply.get("cmd").and_then(Value::as_str) != Some(cmd) {
            return Err(format!("Discord answered a different command than {cmd}"));
        }
        Ok(reply.get("data").cloned().unwrap_or(Value::Null))
    }

    /// `GET_VOICE_SETTINGS`: the current voice settings (`mute`, `deaf`,
    /// `input`/`output` volumes and devices, `mode`, ...).
    pub fn get_voice_settings(&mut self) -> Result<Value, String> {
        self.command(CMD_GET_VOICE_SETTINGS, json!({}))
    }

    /// `SET_VOICE_SETTINGS` with `settings` as the args, e.g.
    /// `{"mute":true,"deaf":false}`. All args are optional fields of the voice
    /// settings object, so send only what should change. Remember: **the
    /// change is reverted when this connection closes**, so a real integration
    /// must keep the connection open.
    pub fn set_voice_settings(&mut self, settings: Value) -> Result<Value, String> {
        self.command(CMD_SET_VOICE_SETTINGS, settings)
    }

    /// `SET_VOICE_SETTINGS {"input":{"volume":v}}`, with `v` clamped to
    /// 0..=[`MAX_INPUT_VOLUME`] (the RPC docs cap the input volume at 100).
    pub fn set_input_volume(&mut self, volume: u32) -> Result<Value, String> {
        self.set_voice_settings(json!({"input": {"volume": clamp_input_volume(volume)}}))
    }

    /// `SET_VOICE_SETTINGS {"output":{"volume":v}}`, with `v` clamped to
    /// 0..=[`MAX_VOLUME`].
    pub fn set_output_volume(&mut self, volume: u32) -> Result<Value, String> {
        self.set_voice_settings(json!({"output": {"volume": clamp_volume(volume)}}))
    }

    /// `SELECT_VOICE_CHANNEL {"channel_id":id,"force":force}` to join a voice
    /// channel. Per Discord's docs, `force` should only be set when the user is
    /// already in a voice channel and has approved being moved by the app;
    /// otherwise Discord answers with error code 5003. (`channel_id: null`
    /// would leave the channel; this method only joins.)
    pub fn select_voice_channel(&mut self, channel_id: &str, force: bool) -> Result<Value, String> {
        validate_id("channel id", channel_id)?;
        self.command(
            CMD_SELECT_VOICE_CHANNEL,
            json!({"channel_id": channel_id, "force": force}),
        )
    }

    /// `SELECT_TEXT_CHANNEL {"channel_id":id}`.
    pub fn select_text_channel(&mut self, channel_id: &str) -> Result<Value, String> {
        validate_id("channel id", channel_id)?;
        self.command(CMD_SELECT_TEXT_CHANNEL, json!({"channel_id": channel_id}))
    }

    /// `SET_USER_VOICE_SETTINGS {"user_id":id,"volume":v,"mute":m,"pan":p}`:
    /// a per-user volume (clamped to 0..=[`MAX_VOLUME`]), mute, and optional
    /// stereo pan `{"left":l,"right":r}` with each side clamped to
    /// 0.0..=[`MAX_PAN`].
    pub fn set_user_voice_settings(
        &mut self,
        user_id: &str,
        volume: u32,
        mute: bool,
        pan: Option<(f64, f64)>,
    ) -> Result<Value, String> {
        validate_id("user id", user_id)?;
        let mut args = json!({"user_id": user_id, "volume": clamp_volume(volume), "mute": mute});
        if let Some((left, right)) = pan {
            args["pan"] = json!({"left": clamp_pan(left), "right": clamp_pan(right)});
        }
        self.command(CMD_SET_USER_VOICE_SETTINGS, args)
    }

    /// `GET_GUILDS`: the user's guilds, for the editor pickers. The reply
    /// `data` is `{"guilds": [...]}`. Unapproved apps are limited to 10 guilds
    /// and 10 channels.
    pub fn get_guilds(&mut self) -> Result<Value, String> {
        self.command(CMD_GET_GUILDS, json!({}))
    }

    /// `GET_CHANNELS {"guild_id":id}`: one guild's channels. The reply `data`
    /// is `{"channels": [...]}`.
    pub fn get_channels(&mut self, guild_id: &str) -> Result<Value, String> {
        validate_id("guild id", guild_id)?;
        self.command(CMD_GET_CHANNELS, json!({"guild_id": guild_id}))
    }

    /// Best effort: a [`OP_CLOSE`] frame, then shutdown. Because Discord reverts
    /// voice settings on disconnect, closing ends this app's control of them.
    pub fn close(&mut self) {
        let deadline = Instant::now() + Duration::from_millis(200);
        if let Ok(payload) = serde_json::to_vec(&json!({"code": 1000, "message": "closing"})) {
            let _ = self.send_frame(OP_CLOSE, &payload, deadline);
        }
        let _ = self.stream.shutdown(Shutdown::Both);
    }

    /// Writes one frame: little-endian opcode, little-endian length, payload.
    fn send_frame(&mut self, opcode: u32, payload: &[u8], deadline: Instant) -> Result<(), String> {
        if payload.len() > MAX_FRAME_BYTES {
            return Err(format!("a Discord message exceeds {MAX_FRAME_BYTES} bytes"));
        }
        let mut frame = Vec::with_capacity(payload.len() + 8);
        frame.extend_from_slice(&opcode.to_le_bytes());
        frame.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        frame.extend_from_slice(payload);
        self.write_all(&frame, deadline)
    }

    /// Reads one complete frame, answering nothing; returns opcode and payload.
    fn read_frame(&mut self, deadline: Instant) -> Result<(u32, Vec<u8>), String> {
        self.fill(8, deadline)?;
        let opcode = u32::from_le_bytes(self.buffer[..4].try_into().unwrap());
        let length = u32::from_le_bytes(self.buffer[4..8].try_into().unwrap()) as usize;
        if length > MAX_FRAME_BYTES {
            return Err(format!(
                "Discord sent a frame larger than {MAX_FRAME_BYTES} bytes"
            ));
        }
        self.fill(8 + length, deadline)?;
        let payload = self.buffer[8..8 + length].to_vec();
        self.buffer.drain(..8 + length);
        Ok((opcode, payload))
    }

    /// Reads the next JSON frame, answering pings, skipping pongs and frames
    /// whose nonce is not `nonce` (when given), and turning an `ERROR` event or
    /// a [`OP_CLOSE`] into an error. `what` names the call in that error.
    fn recv(
        &mut self,
        deadline: Instant,
        nonce: Option<&str>,
        what: &str,
    ) -> Result<Value, String> {
        for _ in 0..MAX_SKIPPED_FRAMES {
            let (opcode, payload) = self.read_frame(deadline)?;
            match opcode {
                OP_PING => self.send_frame(OP_PONG, &payload, deadline)?,
                OP_PONG => {}
                OP_CLOSE => return Err(close_error(&payload)),
                OP_FRAME => {
                    let message: Value = serde_json::from_slice(&payload)
                        .map_err(|_| "Discord sent a frame that is not JSON".to_string())?;
                    if let Some(nonce) = nonce
                        && message.get("nonce").and_then(Value::as_str) != Some(nonce)
                    {
                        continue;
                    }
                    if message.get("evt").and_then(Value::as_str) == Some("ERROR") {
                        return Err(rpc_error(what, &message));
                    }
                    return Ok(message);
                }
                OP_HANDSHAKE => {
                    return Err("Discord sent a handshake frame; only clients send those".into());
                }
                other => return Err(format!("Discord sent a frame with unknown opcode {other}")),
            }
        }
        Err("Discord sent too many frames before the reply".into())
    }

    fn fill(&mut self, length: usize, deadline: Instant) -> Result<(), String> {
        while self.buffer.len() < length {
            self.read_more(deadline)?;
        }
        Ok(())
    }

    fn read_more(&mut self, deadline: Instant) -> Result<(), String> {
        let mut chunk = [0; 4096];
        loop {
            let wait = remaining(deadline)?.min(POLL);
            self.stream
                .set_read_timeout(Some(wait))
                .map_err(|error| format!("could not set a read timeout: {error}"))?;
            match self.stream.read(&mut chunk) {
                Ok(0) => return Err("Discord closed the connection".into()),
                Ok(read) => {
                    self.buffer.extend_from_slice(&chunk[..read]);
                    return Ok(());
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                    ) => {}
                Err(error) => return Err(format!("reading from Discord failed: {error}")),
            }
        }
    }

    fn write_all(&mut self, bytes: &[u8], deadline: Instant) -> Result<(), String> {
        let wait = remaining(deadline)?;
        self.stream
            .set_write_timeout(Some(wait))
            .map_err(|error| format!("could not set a write timeout: {error}"))?;
        self.stream
            .write_all(bytes)
            .map_err(|error| match error.kind() {
                ErrorKind::WouldBlock | ErrorKind::TimedOut => {
                    "timed out writing to Discord".into()
                }
                _ => format!("writing to Discord failed: {error}"),
            })
    }
}

impl fmt::Debug for DiscordIpcClient {
    /// The buffer can hold a reply with an access token, so it is not printed.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DiscordIpcClient")
            .field("path", &self.path)
            .field("timeout", &self.timeout)
            .field("handshaked", &self.client_id.is_some())
            .finish()
    }
}

fn remaining(deadline: Instant) -> Result<Duration, String> {
    let now = Instant::now();
    if now >= deadline {
        return Err("timed out waiting for Discord".to_string());
    }
    Ok(deadline - now)
}

/// An `ERROR` event for `what`. Discord's `message` text is never shown — it
/// can echo request data such as the OAuth code or access token — only the
/// numeric code and a fixed reason.
fn rpc_error(what: &str, message: &Value) -> String {
    let code = message
        .get("data")
        .and_then(|data| data.get("code"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    format!("Discord refused {what} (code {code}){}", error_reason(code))
}

/// The fixed reason for an RPC error code, but only for the codes Discord's
/// RPC page states in prose; the full table is not reproduced here because the
/// same numbers mean different things on close frames and command errors.
/// Unknown codes show as the number only.
fn error_reason(code: u64) -> &'static str {
    match code {
        4006 => ": not authenticated (authorize or authenticate first)",
        5003 => ": already in a voice channel",
        _ => "",
    }
}

/// Why Discord closed the connection, from the close frame's code only (its
/// message text is never shown).
fn close_error(payload: &[u8]) -> String {
    match serde_json::from_slice::<Value>(payload) {
        Ok(message) => {
            let code = message.get("code").and_then(Value::as_u64).unwrap_or(0);
            format!(
                "Discord closed the connection (code {code}){}",
                error_reason(code)
            )
        }
        Err(_) => "Discord closed the connection".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        os::unix::net::UnixListener,
        sync::atomic::{AtomicU64, Ordering},
        thread::{self, JoinHandle},
    };

    const CLIENT_ID: &str = "1234567890123456789";
    const CODE: &str = "oauth-code-abc-123";
    const TOKEN: &str = "access-token-xyz-456";
    const FAST: Duration = Duration::from_millis(600);

    // ---- A scripted fake Discord IPC server on a unix socket. ----

    struct Peer {
        stream: UnixStream,
        buffer: Vec<u8>,
    }

    impl Peer {
        fn read_more(&mut self) -> bool {
            let mut chunk = [0; 4096];
            match self.stream.read(&mut chunk) {
                Ok(0) | Err(_) => false,
                Ok(read) => {
                    self.buffer.extend_from_slice(&chunk[..read]);
                    true
                }
            }
        }

        /// Reads one client frame; `None` on EOF or a malformed header.
        fn read_frame(&mut self) -> Option<(u32, Vec<u8>)> {
            while self.buffer.len() < 8 {
                if !self.read_more() {
                    return None;
                }
            }
            let opcode = u32::from_le_bytes(self.buffer[..4].try_into().unwrap());
            let length = u32::from_le_bytes(self.buffer[4..8].try_into().unwrap()) as usize;
            while self.buffer.len() < 8 + length {
                if !self.read_more() {
                    return None;
                }
            }
            let payload = self.buffer[8..8 + length].to_vec();
            self.buffer.drain(..8 + length);
            Some((opcode, payload))
        }

        /// Reads one client frame and parses it as JSON.
        fn read_json(&mut self) -> Option<(u32, Value)> {
            let (opcode, payload) = self.read_frame()?;
            Some((opcode, serde_json::from_slice(&payload).unwrap()))
        }

        fn send_frame(&mut self, opcode: u32, payload: &[u8]) {
            let mut frame = Vec::with_capacity(payload.len() + 8);
            frame.extend_from_slice(&opcode.to_le_bytes());
            frame.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            frame.extend_from_slice(payload);
            let _ = self.stream.write_all(&frame);
        }

        fn send_json(&mut self, value: Value) {
            self.send_frame(OP_FRAME, value.to_string().as_bytes());
        }

        /// Sends one frame in two writes, to exercise the client's buffering.
        fn send_json_in_chunks(&mut self, value: Value) {
            let mut frame = Vec::new();
            frame.extend_from_slice(&OP_FRAME.to_le_bytes());
            let payload = value.to_string().into_bytes();
            frame.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            frame.extend_from_slice(&payload);
            let middle = frame.len() / 2;
            let _ = self.stream.write_all(&frame[..middle]);
            thread::sleep(Duration::from_millis(30));
            let _ = self.stream.write_all(&frame[middle..]);
        }
    }

    /// Everything the fake server saw.
    #[derive(Default, Debug)]
    struct Seen {
        frames: Vec<(u32, Value)>,
    }

    impl Seen {
        /// `(cmd, args, nonce)` of every FRAME the client sent.
        fn commands(&self) -> Vec<(String, Value, String)> {
            self.frames
                .iter()
                .filter(|(opcode, _)| *opcode == OP_FRAME)
                .map(|(_, message)| {
                    (
                        message["cmd"].as_str().unwrap().to_owned(),
                        message["args"].clone(),
                        message["nonce"].as_str().unwrap().to_owned(),
                    )
                })
                .collect()
        }
    }

    fn temp_socket_path(tag: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        std::env::temp_dir().join(format!(
            "osh-discord-test-{tag}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ))
    }

    fn serve(
        script: impl FnOnce(&mut Peer, &mut Seen) + Send + 'static,
    ) -> (PathBuf, JoinHandle<Seen>) {
        let path = temp_socket_path("ipc");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let join = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut peer = Peer {
                stream,
                buffer: Vec::new(),
            };
            let mut seen = Seen::default();
            script(&mut peer, &mut seen);
            seen
        });
        (path, join)
    }

    /// Serves `script`, connects a client to the fake socket, runs `test`, and
    /// returns what `test` returned plus what the server saw.
    fn with_client<R>(
        script: impl FnOnce(&mut Peer, &mut Seen) + Send + 'static,
        test: impl FnOnce(&mut DiscordIpcClient) -> R,
    ) -> (R, Seen) {
        let (path, server) = serve(script);
        let mut client = DiscordIpcClient::connect_path(&path)
            .unwrap()
            .with_timeout(FAST);
        let result = test(&mut client);
        let seen = server.join().unwrap();
        let _ = std::fs::remove_file(&path);
        (result, seen)
    }

    fn ready() -> Value {
        json!({"cmd":"DISPATCH","evt":"READY","data":{"v":RPC_VERSION,"config":{}}})
    }

    /// Reads the handshake, asserts it, and answers READY.
    fn expect_handshake(peer: &mut Peer, seen: &mut Seen) {
        let (opcode, handshake) = peer.read_json().expect("the handshake frame");
        assert_eq!(opcode, OP_HANDSHAKE);
        assert_eq!(handshake, json!({"v":RPC_VERSION,"client_id":CLIENT_ID}));
        seen.frames.push((opcode, handshake));
        peer.send_json(ready());
    }

    /// Reads one command frame, records it, and returns `(args, nonce)`.
    fn expect_command(peer: &mut Peer, seen: &mut Seen, cmd: &str) -> (Value, String) {
        let (opcode, message) = peer.read_json().expect("a command frame");
        assert_eq!(opcode, OP_FRAME);
        assert_eq!(message["cmd"], json!(cmd));
        let nonce = message["nonce"].as_str().unwrap().to_owned();
        let args = message["args"].clone();
        seen.frames.push((opcode, message));
        (args, nonce)
    }

    fn reply(peer: &mut Peer, cmd: &str, nonce: &str, data: Value) {
        peer.send_json(json!({"cmd":cmd,"evt":null,"data":data,"nonce":nonce}));
    }

    fn assert_no_secret(text: &str) {
        assert!(!text.contains(CODE), "OAuth code leaked: {text}");
        assert!(!text.contains(TOKEN), "access token leaked: {text}");
    }

    // ---- Validation, without any I/O ----

    #[test]
    fn volumes_and_pan_are_clamped_to_discords_ranges() {
        // Output device and per-user volume: 0..=200.
        assert_eq!(clamp_volume(0), 0);
        assert_eq!(clamp_volume(100), 100);
        assert_eq!(clamp_volume(200), 200);
        assert_eq!(clamp_volume(201), 200);
        assert_eq!(clamp_volume(u32::MAX), 200);
        // Input device volume: 0..=100 per the RPC docs.
        assert_eq!(clamp_input_volume(0), 0);
        assert_eq!(clamp_input_volume(100), 100);
        assert_eq!(clamp_input_volume(150), 100);
        assert_eq!(clamp_input_volume(u32::MAX), 100);
        // Pan per side: 0.0..=1.0.
        assert_eq!(clamp_pan(-0.5), 0.0);
        assert_eq!(clamp_pan(0.5), 0.5);
        assert_eq!(clamp_pan(2.0), 1.0);
    }

    #[test]
    fn ids_codes_tokens_and_scopes_are_validated() {
        assert!(validate_id("client id", "1234567890123456789").is_ok());
        assert!(validate_id("client id", "").is_err());
        assert!(validate_id("client id", "12a").is_err());
        assert!(validate_id("client id", &"9".repeat(33)).is_err());
        assert!(validate_code("").is_err());
        assert!(validate_code("abc\n").is_err());
        assert!(validate_code(&"a".repeat(513)).is_err());
        assert!(validate_code("oauth-code").is_ok());
        assert!(validate_token("").is_err());
        assert!(validate_token("token").is_ok());
        assert!(validate_scope("rpc").is_ok());
        assert!(validate_scope("rpc.voice.write").is_ok());
        assert!(validate_scope("rpc voice").is_err());
        assert!(validate_scope("").is_err());
    }

    #[test]
    fn socket_paths_are_the_ten_ipc_sockets_in_order() {
        let paths = socket_paths_in(Path::new("/tmp"));
        assert_eq!(paths.len(), IPC_SOCKET_COUNT as usize);
        assert_eq!(paths[0], PathBuf::from("/tmp/discord-ipc-0"));
        assert_eq!(paths[9], PathBuf::from("/tmp/discord-ipc-9"));
    }

    #[test]
    fn connect_in_scans_until_it_finds_a_socket_and_reports_when_none_exist() {
        let dir = temp_socket_path("empty");
        std::fs::create_dir_all(&dir).unwrap();
        let error = DiscordIpcClient::connect_in(&dir).unwrap_err();
        assert!(error.contains("discord-ipc-0..=9"), "{error}");
        assert!(error.contains("is Discord running"), "{error}");

        // A socket at ipc-3 (not ipc-0) is found and used.
        let path = dir.join("discord-ipc-3");
        let listener = UnixListener::bind(&path).unwrap();
        let server = thread::spawn(move || {
            let _ = listener.accept();
        });
        let client = DiscordIpcClient::connect_in(&dir).unwrap();
        assert!(client.path().ends_with("discord-ipc-3"));
        drop(client);
        server.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- The happy flow over one connection ----

    #[test]
    fn handshake_authorize_and_commands_flow_over_one_connection() {
        let ((), seen) = with_client(
            |peer, seen| {
                expect_handshake(peer, seen);

                let (args, nonce) = expect_command(peer, seen, CMD_AUTHORIZE);
                assert_eq!(
                    args,
                    json!({"client_id":CLIENT_ID,"code":CODE,"scopes":["rpc","rpc.voice.write"]})
                );
                reply(
                    peer,
                    CMD_AUTHORIZE,
                    &nonce,
                    json!({"access_token":TOKEN,"token_type":"Bearer","expires_in":604800}),
                );

                let (args, nonce) = expect_command(peer, seen, CMD_GET_VOICE_SETTINGS);
                assert_eq!(args, json!({}));
                reply(
                    peer,
                    CMD_GET_VOICE_SETTINGS,
                    &nonce,
                    json!({"input":{"volume":80},"output":{"volume":100},"mute":false,"deaf":false}),
                );

                // set_output_volume(250) must clamp to 200.
                let (args, nonce) = expect_command(peer, seen, CMD_SET_VOICE_SETTINGS);
                assert_eq!(args, json!({"output":{"volume":200}}));
                reply(
                    peer,
                    CMD_SET_VOICE_SETTINGS,
                    &nonce,
                    json!({"output":{"volume":200}}),
                );

                let (args, nonce) = expect_command(peer, seen, CMD_SELECT_VOICE_CHANNEL);
                assert_eq!(args, json!({"channel_id":"999888777","force":true}));
                reply(peer, CMD_SELECT_VOICE_CHANNEL, &nonce, Value::Null);

                let (args, nonce) = expect_command(peer, seen, CMD_GET_GUILDS);
                assert_eq!(args, json!({}));
                reply(
                    peer,
                    CMD_GET_GUILDS,
                    &nonce,
                    json!({"guilds":[{"id":"555","name":"Stream Crew"}]}),
                );
            },
            |client| {
                assert!(
                    client
                        .path()
                        .to_string_lossy()
                        .contains("osh-discord-test-")
                );
                let ready = client.handshake(CLIENT_ID).unwrap();
                assert_eq!(ready["v"], json!(RPC_VERSION));
                let auth = client
                    .authorize(Some(CODE), &["rpc", "rpc.voice.write"])
                    .unwrap();
                assert_eq!(auth["access_token"], json!(TOKEN));
                let voice = client.get_voice_settings().unwrap();
                assert_eq!(voice["mute"], json!(false));
                assert_eq!(voice["input"]["volume"], json!(80));
                let set = client.set_output_volume(250).unwrap();
                assert_eq!(set["output"]["volume"], json!(200));
                client.select_voice_channel("999888777", true).unwrap();
                let guilds = client.get_guilds().unwrap();
                assert_eq!(guilds["guilds"][0]["name"], json!("Stream Crew"));
            },
        );
        let commands = seen.commands();
        assert_eq!(
            commands
                .iter()
                .map(|(cmd, _, _)| cmd.as_str())
                .collect::<Vec<_>>(),
            [
                CMD_AUTHORIZE,
                CMD_GET_VOICE_SETTINGS,
                CMD_SET_VOICE_SETTINGS,
                CMD_SELECT_VOICE_CHANNEL,
                CMD_GET_GUILDS,
            ]
        );
        // One nonce per command, all distinct.
        let nonces: Vec<&str> = commands
            .iter()
            .map(|(_, _, nonce)| nonce.as_str())
            .collect();
        let mut unique = nonces.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(nonces.len(), unique.len(), "nonces must be unique");
    }

    #[test]
    fn authenticate_and_the_remaining_commands_send_the_right_args() {
        let ((), seen) = with_client(
            |peer, seen| {
                expect_handshake(peer, seen);

                let (args, nonce) = expect_command(peer, seen, CMD_AUTHENTICATE);
                assert_eq!(args, json!({"access_token":TOKEN}));
                reply(
                    peer,
                    CMD_AUTHENTICATE,
                    &nonce,
                    json!({"id":"42","username":"robert"}),
                );

                let (args, nonce) = expect_command(peer, seen, CMD_SELECT_TEXT_CHANNEL);
                assert_eq!(args, json!({"channel_id":"123456"}));
                reply(peer, CMD_SELECT_TEXT_CHANNEL, &nonce, Value::Null);

                // set_user_voice_settings clamps the volume to 200 and the pan
                // to 0..=1 per side.
                let (args, nonce) = expect_command(peer, seen, CMD_SET_USER_VOICE_SETTINGS);
                assert_eq!(
                    args,
                    json!({"user_id":"42","volume":200,"mute":true,"pan":{"left":1.0,"right":0.0}})
                );
                reply(peer, CMD_SET_USER_VOICE_SETTINGS, &nonce, Value::Null);

                let (args, nonce) = expect_command(peer, seen, CMD_GET_CHANNELS);
                assert_eq!(args, json!({"guild_id":"555"}));
                reply(
                    peer,
                    CMD_GET_CHANNELS,
                    &nonce,
                    json!({"channels":[{"id":"123456","name":"general","type":0}]}),
                );

                // set_input_volume(150) must clamp to the input max of 100.
                let (args, nonce) = expect_command(peer, seen, CMD_SET_VOICE_SETTINGS);
                assert_eq!(args, json!({"input":{"volume":100}}));
                reply(
                    peer,
                    CMD_SET_VOICE_SETTINGS,
                    &nonce,
                    json!({"input":{"volume":100}}),
                );
            },
            |client| {
                client.handshake(CLIENT_ID).unwrap();
                let user = client.authenticate(TOKEN).unwrap();
                assert_eq!(user["username"], json!("robert"));
                client.select_text_channel("123456").unwrap();
                client
                    .set_user_voice_settings("42", 999, true, Some((2.0, -1.0)))
                    .unwrap();
                let channels = client.get_channels("555").unwrap();
                assert_eq!(channels["channels"][0]["name"], json!("general"));
                let set = client.set_input_volume(150).unwrap();
                assert_eq!(set["input"]["volume"], json!(100));
            },
        );
        assert_eq!(
            seen.commands()
                .iter()
                .map(|(cmd, _, _)| cmd.as_str())
                .collect::<Vec<_>>(),
            [
                CMD_AUTHENTICATE,
                CMD_SELECT_TEXT_CHANNEL,
                CMD_SET_USER_VOICE_SETTINGS,
                CMD_GET_CHANNELS,
                CMD_SET_VOICE_SETTINGS,
            ]
        );
    }

    // ---- Frame-level behaviour ----

    #[test]
    fn pings_are_answered_dispatches_with_foreign_nonces_are_skipped_and_split_frames_are_reassembled()
     {
        let (data, _seen) = with_client(
            |peer, seen| {
                expect_handshake(peer, seen);
                let (_args, nonce) = expect_command(peer, seen, CMD_GET_VOICE_SETTINGS);
                // A ping first: the client must pong with the same payload.
                peer.send_frame(OP_PING, b"ping-payload");
                let (opcode, payload) = peer.read_frame().expect("the pong");
                assert_eq!(opcode, OP_PONG);
                assert_eq!(payload, b"ping-payload");
                // A dispatch with a foreign nonce must be skipped.
                peer.send_json(
                    json!({"cmd":"DISPATCH","evt":"VOICE_STATE_UPDATE","data":{"user_id":"42"},"nonce":"not-ours"}),
                );
                // The real reply, delivered in two writes.
                peer.send_json_in_chunks(
                    json!({"cmd":CMD_GET_VOICE_SETTINGS,"evt":null,"data":{"mute":true},"nonce":nonce}),
                );
            },
            |client| {
                client.handshake(CLIENT_ID).unwrap();
                client.get_voice_settings().unwrap()
            },
        );
        assert_eq!(data["mute"], json!(true));
    }

    #[test]
    fn close_sends_a_close_frame() {
        let ((), seen) = with_client(
            |peer, seen| {
                expect_handshake(peer, seen);
                let (opcode, payload) = peer.read_frame().expect("the close frame");
                assert_eq!(opcode, OP_CLOSE);
                let message: Value = serde_json::from_slice(&payload).unwrap();
                assert_eq!(message["code"], json!(1000));
                seen.frames.push((opcode, message));
            },
            |client| {
                client.handshake(CLIENT_ID).unwrap();
                client.close();
            },
        );
        assert_eq!(seen.frames.len(), 2);
    }

    // ---- Error paths ----

    #[test]
    fn a_command_before_the_handshake_fails_without_io() {
        let (error, _) = with_client(
            |_peer, _seen| {},
            |client| client.get_voice_settings().unwrap_err(),
        );
        assert!(error.contains("handshake"), "{error}");
    }

    #[test]
    fn authorize_without_a_code_sends_only_client_id_and_scopes_and_returns_the_code() {
        let (data, seen) = with_client(
            |peer, seen| {
                expect_handshake(peer, seen);
                // The documented flow: no "code" in the args; Discord shows an
                // in-app modal and answers with a code to exchange over REST.
                let (args, nonce) = expect_command(peer, seen, CMD_AUTHORIZE);
                assert_eq!(
                    args,
                    json!({"client_id":CLIENT_ID,"scopes":["rpc","rpc.voice.write"]})
                );
                assert!(args.get("code").is_none());
                reply(peer, CMD_AUTHORIZE, &nonce, json!({"code":CODE}));
            },
            |client| {
                client.handshake(CLIENT_ID).unwrap();
                client.authorize(None, &["rpc", "rpc.voice.write"]).unwrap()
            },
        );
        assert_eq!(data["code"], json!(CODE));
        assert_eq!(seen.commands()[0].0, CMD_AUTHORIZE);
    }

    #[test]
    fn an_error_reply_reports_the_code_but_never_the_server_message_or_secrets() {
        let (error, _) = with_client(
            |peer, seen| {
                expect_handshake(peer, seen);
                let (_args, nonce) = expect_command(peer, seen, CMD_AUTHORIZE);
                reply(peer, CMD_AUTHORIZE, &nonce, json!({"access_token":TOKEN}));
                let (_args, nonce) = expect_command(peer, seen, CMD_GET_VOICE_SETTINGS);
                // Discord's message echoes the OAuth code; it must not be shown.
                peer.send_json(json!({"cmd":CMD_GET_VOICE_SETTINGS,"evt":"ERROR","data":{"code":4006,"message":format!("Unauthorized, bad code {CODE}")},"nonce":nonce}));
            },
            |client| {
                client.handshake(CLIENT_ID).unwrap();
                client.authorize(Some(CODE), &["rpc"]).unwrap();
                client.get_voice_settings().unwrap_err()
            },
        );
        assert!(error.contains("code 4006"), "{error}");
        assert!(error.contains("not authenticated"), "{error}");
        assert_no_secret(&error);
        assert!(!error.contains("Unauthorized"), "{error}");
    }

    #[test]
    fn a_reply_for_a_different_command_is_an_error() {
        let (error, _) = with_client(
            |peer, seen| {
                expect_handshake(peer, seen);
                let (_args, nonce) = expect_command(peer, seen, CMD_GET_VOICE_SETTINGS);
                peer.send_json(json!({"cmd":CMD_GET_GUILDS,"evt":null,"data":[],"nonce":nonce}));
            },
            |client| {
                client.handshake(CLIENT_ID).unwrap();
                client.get_voice_settings().unwrap_err()
            },
        );
        assert!(error.contains("different command"), "{error}");
    }

    #[test]
    fn a_close_frame_from_discord_is_an_error_with_the_code() {
        let (error, _) = with_client(
            |peer, _seen| {
                let _ = peer.read_json();
                peer.send_frame(
                    OP_CLOSE,
                    json!({"code":4000,"message":"Invalid Client ID"})
                        .to_string()
                        .as_bytes(),
                );
            },
            |client| client.handshake(CLIENT_ID).unwrap_err(),
        );
        assert!(
            error.contains("closed the connection (code 4000)"),
            "{error}"
        );
        // The close frame's message text is never shown.
        assert!(!error.contains("Invalid Client ID"), "{error}");
    }

    #[test]
    fn an_early_eof_an_oversized_frame_and_malformed_json_are_errors() {
        // EOF while waiting for the READY.
        let (error, _) = with_client(
            |peer, _seen| {
                let _ = peer.read_json();
                // drop the stream
            },
            |client| client.handshake(CLIENT_ID).unwrap_err(),
        );
        assert!(error.contains("closed the connection"), "{error}");

        // A frame header announcing more than MAX_FRAME_BYTES.
        let (error, _) = with_client(
            |peer, _seen| {
                let _ = peer.read_json();
                let mut header = Vec::new();
                header.extend_from_slice(&OP_FRAME.to_le_bytes());
                header.extend_from_slice(&((MAX_FRAME_BYTES + 1) as u32).to_le_bytes());
                let _ = peer.stream.write_all(&header);
            },
            |client| client.handshake(CLIENT_ID).unwrap_err(),
        );
        assert!(error.contains("larger than"), "{error}");

        // A frame that is not JSON.
        let (error, _) = with_client(
            |peer, _seen| {
                let _ = peer.read_json();
                peer.send_frame(OP_FRAME, b"not json");
            },
            |client| client.handshake(CLIENT_ID).unwrap_err(),
        );
        assert!(error.contains("not JSON"), "{error}");
    }

    #[test]
    fn a_silent_server_times_out_within_the_deadline() {
        let (error, _) = with_client(
            |peer, seen| {
                expect_handshake(peer, seen);
                let _ = expect_command(peer, seen, CMD_GET_VOICE_SETTINGS);
                thread::sleep(Duration::from_millis(900));
            },
            |client| {
                client.handshake(CLIENT_ID).unwrap();
                client.get_voice_settings().unwrap_err()
            },
        );
        assert!(error.contains("timed out"), "{error}");
    }

    #[test]
    fn connecting_to_a_missing_socket_fails_cleanly() {
        let path = temp_socket_path("missing");
        let error = DiscordIpcClient::connect_path(&path).unwrap_err();
        assert!(error.contains("could not connect"), "{error}");
        assert!(error.contains("missing"), "{error}");
    }
}
