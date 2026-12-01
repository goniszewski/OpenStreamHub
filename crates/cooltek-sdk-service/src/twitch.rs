//! Twitch control over the Helix API (`https://api.twitch.tv/helix`) and
//! OAuth (`https://id.twitch.tv/oauth2`), for the twelve `twitch_*` actions.
//!
//! **API verification note (web-checked 2026-04 against dev.twitch.tv and
//! the Helix reference, recorded here because docs/research is owned
//! elsewhere).** Confirmed current: device authorization grant —
//! `POST https://id.twitch.tv/oauth2/device/code` (form `client_id`,
//! `scope`) returning `device_code`, `user_code`, `verification_uri`,
//! `expires_in`, `interval`, polled with `POST https://id.twitch.tv/oauth2/token`
//! (`grant_type=urn:ietf:params:oauth:grant-type:device_code`, `device_code`,
//! `client_id`; poll errors `authorization_pending`, `slow_down`,
//! `access_denied`, `expired_token`); refresh — `POST /oauth2/token`
//! (`grant_type=refresh_token`, `refresh_token`, `client_id`, no client
//! secret for public clients, 401 when the refresh token is revoked);
//! validate — `GET /oauth2/validate` with `Authorization: OAuth <token>`
//! (`Bearer` also accepted) returning `client_id`, `login`, `scopes`,
//! `user_id`, `expires_in`. Helix calls carry `Authorization: Bearer <token>`
//! and `Client-Id`; errors are `{"error","status","message"}` and 429 is the
//! rate limit. Scopes confirmed per endpoint: Send Chat Message
//! `POST /helix/chat/messages` needs `user:write:chat` (message max 500
//! characters); Delete Chat Messages `DELETE /helix/moderation/chat` needs
//! `moderator:manage:chat_messages`; Update Chat Settings
//! `GET`/`PATCH /helix/chat/settings` needs `moderator:manage:chat_settings`
//! (`emote_mode`, `follower_mode` + `follower_mode_duration` 0..=129600
//! minutes, `slow_mode` + `slow_mode_wait_time` 3..=120 s, `subscriber_mode`;
//! `moderator_id` query param); Shield Mode `GET`/`PUT
//! /helix/moderation/shield_mode` needs `moderator:manage:shield_mode`;
//! Start Commercial `POST /helix/channels/commercial` needs
//! `channel:edit:commercial`, `length` one of 30..180 in 30 s steps, channel
//! must be live; Modify Channel `PATCH /helix/channels` needs
//! `channel:manage:broadcast`, `title` max 140 characters; Create Stream
//! Marker `POST /helix/streams/markers` needs `channel:manage:broadcast`,
//! `description` max 140 characters, fails when not live; Create Clip
//! `POST /helix/clips?broadcaster_id=` needs `clips:edit`, fails when not
//! live, returns `data[0].id` and `edit_url`; Search Categories
//! `GET /helix/search/categories?query=` and Get Users `GET /helix/users`
//! need no extra scope with a user token. NOT verified against a live
//! account: no token was ever used, so request/response shapes come from
//! the docs and from a static reading of the official app
//! (`docs/research/masterhub-twitch-actions.md`); the device-code endpoint
//! path `/oauth2/device/code` is the long-documented one (the 2025 docs
//! page also shows `/oauth2/device`).
//!
//! **Transport.** The crate has no TLS and no async runtime, so HTTPS goes
//! through `/usr/bin/curl` as a bounded subprocess (the `osascript` pattern
//! of [`crate::macos`]). The whole curl configuration — URL, method, headers
//! (which carry the access token), body, timeouts — is written to the
//! child's **stdin** (`curl -K -`); argv holds only `-sS -K - -w …`, so
//! `ps` never shows a token. The config also sets `noproxy = "*"` so no
//! proxy environment variable can redirect the call, and curl is started
//! without `-L`, so redirects are not followed. The HTTP layer is the
//! [`Transport`] trait: [`CurlTransport`] in production, a scripted fake in
//! tests.
//!
//! **Security properties.**
//!
//! - **Bring-your-own app.** The user registers their own Twitch application
//!   and enters its client id in Settings; no client id or secret is built
//!   in (the official app ships both; neither is copied). Sign-in uses the
//!   Device Code Grant, which needs no client secret: the user opens the
//!   verification URL and types the code. No constant `state` anywhere.
//! - **The tokens never leave memory.** [`TwitchToken`] has no `Display` or
//!   `Serialize`, its `Debug` prints `<redacted>`, and every error is passed
//!   through a redactor that replaces both tokens before the text is
//!   returned. Tokens reach a `masterhub-service` run on its stdin pipe only
//!   (`--twitch-token-stdin`, two lines: access then refresh, after the OBS
//!   password and Streamlabs token lines), never in argv, a file, a profile
//!   or a log.
//! - **Bounded input.** Tokens and the client id are bounded
//!   ([`MAX_TOKEN_BYTES`], [`MAX_CLIENT_ID_BYTES`]), request bodies at most
//!   [`MAX_BODY_BYTES`], the curl config fits the subprocess stdin limit,
//!   replies are bounded by the subprocess output limit, and a whole action
//!   shares one deadline (at most [`DEFAULT_TIMEOUT`]).
//! - **Own channel only.** `broadcaster_id` and `moderator_id` are always
//!   the signed-in user, resolved once per action through
//!   `GET /helix/users`.
//! - **Every call checks its HTTP status.** A 401 refreshes the token once
//!   and retries once; a failed refresh, a 429 rate limit and an offline
//!   channel (markers, ads, clips answer 400 with a message) are action
//!   errors. Server text in an error is redacted, sanitized and cut short.
//! - **URLs are fixed.** Only `api.twitch.tv` and `id.twitch.tv` are ever
//!   contacted; the clip URL opened by `twitch_open_last_clip` is built from
//!   the clip id Twitch returned and opened through the host's validated
//!   `open_url` path.

use crate::host::process::{Process, ProcessRequest, SystemProcessRunner, SystemSleeper};
use crate::profile::{Action, TwitchModeOp};
use serde_json::{Value, json};
use std::{
    fmt,
    io::BufRead,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// Upper bound on one Twitch action: every Helix call, a refresh and a
/// retry, all inside this deadline. Longer than OBS's loopback 3 s because
/// the call leaves the machine.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(8);
/// Largest accepted OAuth token (access or refresh), in UTF-8 bytes.
pub const MAX_TOKEN_BYTES: usize = 256;
/// Largest accepted Twitch application client id, in UTF-8 bytes.
pub const MAX_CLIENT_ID_BYTES: usize = 64;
/// Largest request body sent to Twitch, in UTF-8 bytes.
pub const MAX_BODY_BYTES: usize = 4 * 1024;
/// Largest category search query, in UTF-8 bytes.
pub const MAX_CATEGORY_QUERY_BYTES: usize = 128;
/// Largest remembered clip URL, in UTF-8 bytes.
pub const MAX_CLIP_URL_BYTES: usize = 512;
/// `action_unavailable` reason for a `twitch_*` action in a run without a
/// Twitch client id and tokens.
pub const TWITCH_UNAVAILABLE: &str = "Twitch is not configured for this run (turn on Twitch in OpenStreamHub Settings and sign in, or pass --twitch-client-id with --twitch-token-stdin); no action was taken";

/// The record a service writes after a Helix 401, asking the app to renew
/// the token; the app answers by pushing a new access token over the control
/// channel (`twitch_token`).
pub const TOKEN_REJECTED_RECORD: &str = "twitch_token_rejected";

/// The answer to an action run after Twitch was turned off or signed out.
pub const TWITCH_DISABLED: &str = "Twitch was turned off or signed out in OpenStreamHub while this run was active; no action was taken (start the profile again to use Twitch)";

/// The `twitch_disable` control request: the app's way to stop a running
/// service from sending anything more to Twitch.
pub fn disable_request() -> Value {
    json!({"type": "twitch_disable"})
}

/// Called after a 401, so the app can renew the token.
pub type RejectedHook = Arc<dyn Fn() + Send + Sync>;

/// The `twitch_token` control request carrying `token`: the only place a
/// token is serialized for the control channel.
pub fn token_push_request(token: &TwitchToken) -> Value {
    json!({"type": "twitch_token", "access_token": token.as_str()})
}

/// The Helix API root. Fixed; a profile can never name a host.
pub const HELIX: &str = "https://api.twitch.tv/helix";
/// The OAuth root. Fixed.
pub const OAUTH: &str = "https://id.twitch.tv/oauth2";
/// The only two hosts this module contacts.
pub const HOSTS: [&str; 2] = ["api.twitch.tv", "id.twitch.tv"];

const CURL: &str = "/usr/bin/curl";
/// The scopes asked for at device sign-in: the union of what the twelve
/// actions need (verified list in the module docs).
pub const SIGN_IN_SCOPES: &str = "user:write:chat moderator:manage:chat_messages moderator:manage:chat_settings moderator:manage:shield_mode channel:edit:commercial channel:manage:broadcast clips:edit";
/// The device-code grant type, as RFC 8628 names it.
const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";

// ---- The HTTP layer: the one place to change after a live check. ----

/// One HTTPS request. Never `Debug`-printed: `auth` carries the token.
pub(crate) struct HttpRequest {
    /// `GET`, `POST`, `PATCH`, `PUT` or `DELETE`.
    pub method: &'static str,
    /// Absolute URL, already query-encoded.
    pub url: String,
    /// Body, already serialized, at most [`MAX_BODY_BYTES`].
    pub body: Option<String>,
    /// `Content-Type` of the body, when there is one.
    pub content_type: Option<&'static str>,
    /// `Authorization` scheme (`Bearer` for Helix, `OAuth` for /validate)
    /// and token, when the call is authenticated.
    pub auth: Option<(&'static str, String)>,
}

/// One HTTPS reply: the status and the body, bounded by the subprocess
/// output limit.
pub(crate) struct HttpResponse {
    pub status: u16,
    pub body: String,
}

impl fmt::Debug for HttpResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The body can echo server text; never print it.
        write!(
            formatter,
            "HttpResponse {{ status: {}, body: <{} bytes> }}",
            self.status,
            self.body.len()
        )
    }
}

/// Sends one HTTPS request. Production sends it through `/usr/bin/curl`;
/// tests inject canned replies.
pub(crate) trait Transport: Send {
    fn call(&mut self, request: &HttpRequest, timeout: Duration) -> Result<HttpResponse, String>;

    /// Arms the transport's cancellation flag, when it has one.
    fn set_cancellation(&mut self, _flag: Arc<AtomicBool>) {}
}

/// Escapes a value for a double-quoted curl config line.
fn config_escape(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

/// The curl configuration for `request`, written to the child's stdin. The
/// token appears here (in a `header` line) and nowhere else: argv is only
/// `-sS -K - -w …`.
fn curl_config(request: &HttpRequest, client_id: &str, timeout: Duration) -> String {
    let mut config = String::with_capacity(512 + request.body.as_deref().map_or(0, str::len));
    config.push_str(&format!("url = \"{}\"\n", config_escape(&request.url)));
    config.push_str(&format!("request = \"{}\"\n", request.method));
    config.push_str(&format!(
        "header = \"Client-Id: {}\"\n",
        config_escape(client_id)
    ));
    if let Some((scheme, token)) = &request.auth {
        config.push_str(&format!(
            "header = \"Authorization: {scheme} {}\"\n",
            config_escape(token)
        ));
    }
    if let Some(body) = &request.body {
        if let Some(content_type) = request.content_type {
            config.push_str(&format!("header = \"Content-Type: {content_type}\"\n"));
        }
        config.push_str(&format!("data = \"{}\"\n", config_escape(body)));
    }
    // No proxy environment variable may redirect the call; no redirect is
    // followed (curl is started without -L).
    config.push_str("noproxy = \"*\"\n");
    config.push_str("connect-timeout = 3\n");
    config.push_str(&format!("max-time = {}\n", timeout.as_secs() + 1));
    config
}

/// The production transport: one `/usr/bin/curl -K -` subprocess per
/// request, config on stdin, bounded by the dispatcher's `Process`.
pub(crate) struct CurlTransport {
    client_id: TwitchClientId,
    cancellation: Option<Arc<AtomicBool>>,
}

impl CurlTransport {
    pub(crate) fn new(client_id: TwitchClientId) -> Self {
        Self {
            client_id,
            cancellation: None,
        }
    }
}

impl Transport for CurlTransport {
    fn call(&mut self, request: &HttpRequest, timeout: Duration) -> Result<HttpResponse, String> {
        let config = curl_config(request, self.client_id.as_str(), timeout);
        let mut process = Process::new(
            Box::new(SystemProcessRunner {
                cancellation: self.cancellation.clone(),
            }),
            Box::new(SystemSleeper),
        );
        // -w appends "\n<status>" after the body; none of these arguments
        // can carry a token.
        let output = process.run_bounded(ProcessRequest {
            program: CURL,
            args: vec![
                "-sS".into(),
                "-K".into(),
                "-".into(),
                "-w".into(),
                "\\n%{http_code}".into(),
            ],
            stdin: Some(config.into_bytes()),
            timeout,
            ..ProcessRequest::default()
        })?;
        if !output.success {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let details = crate::obs::sanitize(&stderr);
            return Err(if details.trim().is_empty() {
                format!("curl could not reach Twitch ({})", output.status)
            } else {
                format!(
                    "curl could not reach Twitch ({}): {}",
                    output.status,
                    details.trim()
                )
            });
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let Some((body, status)) = stdout.rsplit_once('\n') else {
            return Err("curl did not report an HTTP status".into());
        };
        let status: u16 = status
            .trim()
            .parse()
            .map_err(|_| "curl reported a status that is not a number".to_string())?;
        Ok(HttpResponse {
            status,
            body: body.to_string(),
        })
    }

    fn set_cancellation(&mut self, flag: Arc<AtomicBool>) {
        self.cancellation = Some(flag);
    }
}

// ---- The credentials. ----

/// A Twitch application client id. Public by nature (it travels as the
/// `--twitch-client-id` argument), but still bounded and alphanumeric.
#[derive(Clone, Eq, PartialEq)]
pub struct TwitchClientId(String);

impl TwitchClientId {
    /// Accepts a nonempty id of at most [`MAX_CLIENT_ID_BYTES`] bytes of
    /// ASCII letters and digits. Errors never contain the id's content.
    pub fn new(id: String) -> Result<Self, String> {
        if id.is_empty() || id.len() > MAX_CLIENT_ID_BYTES {
            return Err(format!(
                "Twitch client id must be nonempty and at most {MAX_CLIENT_ID_BYTES} bytes"
            ));
        }
        if !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err("Twitch client id must be ASCII letters and digits only".into());
        }
        Ok(Self(id))
    }

    /// Parses the `--twitch-client-id` argument.
    pub fn parse(value: &str) -> Result<Self, String> {
        Self::new(value.to_owned())
    }

    /// The id as entered (it is public; it travels as a CLI argument).
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for TwitchClientId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl fmt::Debug for TwitchClientId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "TwitchClientId({})", self.0)
    }
}

/// An OAuth access or refresh token, held only in memory.
///
/// It has no `Display` or `Serialize`; `Debug` prints `<redacted>`. Like
/// [`crate::streamlabs::StreamlabsToken`] it is not zeroed on drop.
#[derive(Clone, Eq, PartialEq)]
pub struct TwitchToken(String);

impl TwitchToken {
    /// Accepts a nonempty token of at most [`MAX_TOKEN_BYTES`] bytes without
    /// control characters. Errors never contain the token.
    pub fn new(token: String) -> Result<Self, String> {
        if token.is_empty() || token.len() > MAX_TOKEN_BYTES {
            return Err(format!(
                "Twitch token must be nonempty and at most {MAX_TOKEN_BYTES} bytes"
            ));
        }
        if token.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err("Twitch token must not contain whitespace or control characters".into());
        }
        Ok(Self(token))
    }

    /// Reads the token from the next line of `reader` (the
    /// `--twitch-token-stdin` channel: the access token line, then the
    /// refresh token line, after the OBS password and Streamlabs token
    /// lines when those are given): at most [`MAX_TOKEN_BYTES`] bytes of
    /// UTF-8 followed by an optional `\n` (or `\r\n`) or end of input.
    pub fn read_line(reader: impl BufRead) -> Result<Self, String> {
        let mut bytes = Vec::new();
        reader
            .take(MAX_TOKEN_BYTES as u64 + 3)
            .read_until(b'\n', &mut bytes)
            .map_err(|error| format!("could not read the Twitch token: {}", error.kind()))?;
        if bytes.last() == Some(&b'\n') {
            bytes.pop();
            if bytes.last() == Some(&b'\r') {
                bytes.pop();
            }
        } else if bytes.len() > MAX_TOKEN_BYTES {
            return Err(format!(
                "Twitch token must be nonempty and at most {MAX_TOKEN_BYTES} bytes"
            ));
        }
        let token =
            String::from_utf8(bytes).map_err(|_| "Twitch token must be valid UTF-8".to_string())?;
        Self::new(token)
    }

    /// The exact bytes [`TwitchToken::read_line`] accepts: the token and a
    /// newline. The only way to read the token outside this module, for a
    /// supervisor that writes it to a child's stdin pipe.
    pub fn stdin_line(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.0.len() + 1);
        bytes.extend_from_slice(self.0.as_bytes());
        bytes.push(b'\n');
        bytes
    }

    fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for TwitchToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("TwitchToken(<redacted>)")
    }
}

/// The token pair of one signed-in user.
#[derive(Clone)]
struct Tokens {
    access: TwitchToken,
    refresh: TwitchToken,
}

// ---- The client. ----

/// Talks to Twitch Helix and OAuth for the `twitch_*` actions, one curl
/// subprocess per request. Constructing it performs no I/O.
pub struct TwitchClient {
    client_id: TwitchClientId,
    tokens: Arc<Mutex<Option<Tokens>>>,
    transport: Arc<Mutex<Box<dyn Transport>>>,
    timeout: Duration,
    cancellation: Option<Arc<AtomicBool>>,
    /// The clip `twitch_create_clip` last made in this run, as the URL
    /// `twitch_open_last_clip` opens. In memory only: it does not survive a
    /// restart, like the official app's.
    last_clip: Arc<Mutex<Option<String>>>,
    /// Called after a 401, so the app can renew the token.
    rejected: Option<RejectedHook>,
    /// Set by the app's `twitch_disable` control request when Twitch is turned
    /// off or signed out while this run lives; shared by every clone and
    /// checked before each request, so nothing is sent afterwards.
    disabled: Arc<AtomicBool>,
}

impl Clone for TwitchClient {
    fn clone(&self) -> Self {
        Self {
            client_id: self.client_id.clone(),
            tokens: Arc::clone(&self.tokens),
            transport: Arc::clone(&self.transport),
            timeout: self.timeout,
            cancellation: self.cancellation.clone(),
            last_clip: Arc::clone(&self.last_clip),
            rejected: self.rejected.clone(),
            disabled: Arc::clone(&self.disabled),
        }
    }
}

impl fmt::Debug for TwitchClient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TwitchClient")
            .field("client_id", &self.client_id)
            .field("tokens", &self.tokens.lock().map(|_| "<redacted>"))
            .field("timeout", &self.timeout)
            .finish()
    }
}

impl TwitchClient {
    /// A client for the user's own application `client_id`, signed in with
    /// `access` and `refresh`. The tokens are held in memory only.
    pub fn new(client_id: TwitchClientId, access: TwitchToken, refresh: TwitchToken) -> Self {
        Self::with_transport(
            client_id.clone(),
            Some((access, refresh)),
            Box::new(CurlTransport::new(client_id)),
        )
    }

    /// A client that can only run the device sign-in (no tokens yet).
    pub fn for_sign_in(client_id: TwitchClientId) -> Self {
        Self::with_transport(
            client_id.clone(),
            None,
            Box::new(CurlTransport::new(client_id)),
        )
    }

    /// The client with a test transport and optional tokens. Tests only.
    pub(crate) fn with_transport(
        client_id: TwitchClientId,
        tokens: Option<(TwitchToken, TwitchToken)>,
        transport: Box<dyn Transport>,
    ) -> Self {
        let tokens = tokens.map(|(access, refresh)| Tokens { access, refresh });
        Self {
            timeout: DEFAULT_TIMEOUT,
            tokens: Arc::new(Mutex::new(tokens)),
            transport: Arc::new(Mutex::new(transport)),
            cancellation: None,
            last_clip: Arc::new(Mutex::new(None)),
            rejected: None,
            disabled: Arc::new(AtomicBool::new(false)),
            client_id,
        }
    }

    /// Stops this run (and every clone of the client) from sending anything
    /// to Twitch: the app turned Twitch off or signed out while it lives. A
    /// restart under the new settings is the only way back.
    pub fn disable(&self) {
        self.disabled.store(true, Ordering::Release);
    }

    /// Whether [`TwitchClient::disable`] was called.
    pub fn is_disabled(&self) -> bool {
        self.disabled.load(Ordering::Acquire)
    }

    /// Shortens the per-action deadline; it never exceeds [`DEFAULT_TIMEOUT`].
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout.min(DEFAULT_TIMEOUT);
        self
    }

    /// Stops before each request, and while a request runs, once `flag` is set.
    pub fn with_cancellation(mut self, flag: Arc<AtomicBool>) -> Self {
        if let Ok(mut transport) = self.transport.lock() {
            transport.set_cancellation(flag.clone());
        }
        self.cancellation = Some(flag);
        self
    }

    /// The configured application client id.
    pub fn client_id(&self) -> &TwitchClientId {
        &self.client_id
    }

    fn tokens(&self) -> Option<Tokens> {
        self.tokens.lock().ok()?.clone()
    }

    /// Replaces the held tokens (after sign-in or a refresh).
    pub fn set_tokens(&self, access: TwitchToken, refresh: TwitchToken) {
        if let Ok(mut held) = self.tokens.lock() {
            *held = Some(Tokens { access, refresh });
        }
    }

    /// Replaces the access token only (the `twitch_token` control request,
    /// after the app refreshed the pair and handed the new one over).
    pub fn set_access_token(&self, token: TwitchToken) -> Result<(), String> {
        let mut held = self
            .tokens
            .lock()
            .map_err(|_| "the Twitch sign-in is unavailable".to_string())?;
        match &mut *held {
            Some(tokens) => tokens.access = token,
            None => return Err("Twitch is not signed in for this run".to_string()),
        }
        Ok(())
    }

    /// Calls `hook` after every 401 the API answers to a request.
    pub fn with_rejected_hook(mut self, hook: RejectedHook) -> Self {
        self.rejected = Some(hook);
        self
    }

    /// Whether tokens are held, without reading them.
    pub fn is_signed_in(&self) -> bool {
        self.tokens
            .lock()
            .map(|held| held.is_some())
            .unwrap_or(false)
    }

    /// The URL `twitch_open_last_clip` would open, when a clip was created
    /// in this run.
    pub fn last_clip_url(&self) -> Option<String> {
        self.last_clip.lock().ok()?.clone()
    }

    fn set_last_clip(&self, url: String) {
        if let Ok(mut slot) = self.last_clip.lock() {
            *slot = Some(url);
        }
    }

    fn check_cancellation(&self) -> Result<(), String> {
        if self
            .cancellation
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Acquire))
        {
            return Err("Twitch: action execution cancelled".into());
        }
        Ok(())
    }

    /// Runs a Twitch action: every Helix call, a refresh and one retry,
    /// inside one deadline. An action that does not talk to Twitch fails
    /// without any I/O. No retry beyond the single 401 refresh; after an
    /// error an earlier request may already have taken effect.
    pub fn run(&self, action: &Action) -> Result<(), String> {
        if !action.uses_twitch()
            || matches!(
                action,
                Action::MultiAction { .. } | Action::Conditional { .. }
            )
        {
            return Err("this action does not talk to Twitch; no action was taken".into());
        }
        if matches!(action, Action::TwitchOpenLastClip) {
            return Err(
                "twitch_open_last_clip opens its URL through the host's open_url; no request was sent"
                    .into(),
            );
        }
        if self.is_disabled() {
            return Err(TWITCH_DISABLED.into());
        }
        self.check_cancellation()?;
        let deadline = Instant::now() + self.timeout;
        let mut session = Session {
            client: self,
            deadline,
            user: None,
        };
        let result = run_action(&mut session, action);
        result.map_err(|error| self.error(error))
    }

    /// Replaces every token occurrence in `text` before it can reach an
    /// error, a log or a diagnostic.
    fn redact(&self, text: &str) -> String {
        match self.tokens() {
            Some(tokens) => text
                .replace(tokens.access.as_str(), "<redacted>")
                .replace(tokens.refresh.as_str(), "<redacted>"),
            None => text.to_string(),
        }
    }

    fn error(&self, detail: String) -> String {
        format!("Twitch: {}", self.redact(&detail))
    }

    /// "Test connection": validates the access token (refreshing once on a
    /// 401), checks it belongs to the configured application, then reads the
    /// signed-in user. Neither token nor any Twitch text is ever returned.
    pub fn probe(&self) -> TwitchStatus {
        let Some(tokens) = self.tokens() else {
            return TwitchStatus::NotSignedIn;
        };
        let deadline = Instant::now() + self.timeout;
        let mut session = Session {
            client: self,
            deadline,
            user: None,
        };
        match session.validate(&tokens.access) {
            Ok(_) => {}
            Err(status) => return status,
        }
        match session.user() {
            Ok(_) => TwitchStatus::Connected,
            Err(_) => TwitchStatus::Failed,
        }
    }

    /// Validates the held access token (`GET /oauth2/validate`), refreshing
    /// once on a 401, and returns Twitch's `expires_in` in seconds.
    /// `Err(TokenRefused)` means the token and the refresh were both refused.
    pub fn validate_token(&self) -> Result<u64, TwitchStatus> {
        let Some(tokens) = self.tokens() else {
            return Err(TwitchStatus::NotSignedIn);
        };
        let deadline = Instant::now() + self.timeout;
        let mut session = Session {
            client: self,
            deadline,
            user: None,
        };
        session.validate(&tokens.access)
    }

    /// Refreshes the pair once and returns the new tokens, which this client
    /// already holds. `Rejected` means the refresh token is gone: sign in again.
    pub fn refresh_tokens(&self) -> Result<(TwitchToken, TwitchToken), RefreshError> {
        let deadline = Instant::now() + self.timeout;
        let mut session = Session {
            client: self,
            deadline,
            user: None,
        };
        session.refresh()?;
        self.tokens()
            .map(|tokens| (tokens.access, tokens.refresh))
            .ok_or_else(|| RefreshError::Failed("the refreshed pair was not held".into()))
    }

    /// Best-effort `POST /oauth2/revoke` for the held access token (sign-out).
    /// A failure is ignored.
    pub fn revoke(&self) {
        let Some(tokens) = self.tokens() else {
            return;
        };
        let deadline = Instant::now() + self.timeout;
        let mut session = Session {
            client: self,
            deadline,
            user: None,
        };
        let body = form(&[
            ("client_id", self.client_id.as_str()),
            ("token", tokens.access.as_str()),
        ]);
        let _ = session.raw(HttpRequest {
            method: "POST",
            url: format!("{OAUTH}/revoke"),
            body: Some(body),
            content_type: Some("application/x-www-form-urlencoded"),
            auth: None,
        });
    }

    /// The signed-in user's `(id, login)` through `GET /helix/users`.
    pub fn signed_in_user(&self) -> Result<(String, String), String> {
        let deadline = Instant::now() + self.timeout;
        let mut session = Session {
            client: self,
            deadline,
            user: None,
        };
        session.user().cloned()
    }

    /// Starts the device sign-in: asks Twitch for a device code and the
    /// URL the user opens to authorize this application. The returned
    /// `device_code` is a secret (it is redacted in `Debug`); the user code
    /// and verification URL are shown to the user.
    pub fn start_device_sign_in(&self) -> Result<DeviceSignIn, String> {
        let deadline = Instant::now() + self.timeout;
        let mut session = Session {
            client: self,
            deadline,
            user: None,
        };
        let body = form(&[
            ("client_id", self.client_id.as_str()),
            ("scope", SIGN_IN_SCOPES),
        ]);
        let response = session.raw(HttpRequest {
            method: "POST",
            url: format!("{OAUTH}/device/code"),
            body: Some(body),
            content_type: Some("application/x-www-form-urlencoded"),
            auth: None,
        })?;
        let body = self.parse(response, "the device sign-in")?;
        let field = |name: &str| {
            body.get(name)
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        };
        Ok(DeviceSignIn {
            device_code: TwitchToken::new(
                field("device_code").ok_or("Twitch response has no device_code")?,
            )
            .map_err(|_| "Twitch sent an unusable device_code".to_string())?,
            user_code: field("user_code").ok_or("Twitch response has no user_code")?,
            verification_uri: field("verification_uri")
                .ok_or("Twitch response has no verification_uri")?,
            expires_in: body.get("expires_in").and_then(Value::as_u64).unwrap_or(0) as u32,
            interval: body.get("interval").and_then(Value::as_u64).unwrap_or(5) as u32,
        })
    }

    /// Polls the device sign-in once. `Pending` means the user has not
    /// finished yet; `Done` carries the new tokens (the app keeps them in
    /// the Keychain).
    pub fn poll_device_sign_in(&self, device_code: &TwitchToken) -> Result<DevicePoll, String> {
        let deadline = Instant::now() + self.timeout;
        let mut session = Session {
            client: self,
            deadline,
            user: None,
        };
        let body = form(&[
            ("grant_type", DEVICE_GRANT),
            ("device_code", device_code.as_str()),
            ("client_id", self.client_id.as_str()),
        ]);
        let response = session.raw(HttpRequest {
            method: "POST",
            url: format!("{OAUTH}/token"),
            body: Some(body),
            content_type: Some("application/x-www-form-urlencoded"),
            auth: None,
        })?;
        let result = match response.status {
            200 => {
                let body = self.parse(response, "the device sign-in")?;
                let access = body
                    .get("access_token")
                    .and_then(Value::as_str)
                    .and_then(|t| TwitchToken::new(t.to_owned()).ok());
                let refresh = body
                    .get("refresh_token")
                    .and_then(Value::as_str)
                    .and_then(|t| TwitchToken::new(t.to_owned()).ok());
                match (access, refresh) {
                    (Some(access), Some(refresh)) => Ok(DevicePoll::Done {
                        access,
                        refresh,
                        expires_in: body.get("expires_in").and_then(Value::as_u64).unwrap_or(0)
                            as u32,
                    }),
                    _ => Err("Twitch's sign-in reply has no usable tokens".into()),
                }
            }
            400 => {
                let error = serde_json::from_str::<Value>(&response.body)
                    .ok()
                    .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_owned))
                    .unwrap_or_default();
                match error.as_str() {
                    "authorization_pending" => Ok(DevicePoll::Pending),
                    "slow_down" => Ok(DevicePoll::SlowDown),
                    "access_denied" => Ok(DevicePoll::Denied),
                    "expired_token" => Ok(DevicePoll::Expired),
                    _ => Err("Twitch refused the device sign-in poll (HTTP 400)".into()),
                }
            }
            status => Err(format!(
                "Twitch answered the sign-in poll with HTTP {status}"
            )),
        };
        result.map_err(|error| self.error(error))
    }

    /// The category (game) names matching `query`, for the editor's category
    /// field: `GET /helix/search/categories`. Each name once, only names a
    /// profile can save, at most [`crate::obs::MAX_LISTED_NAMES`].
    pub fn list_categories(&self, query: &str) -> Result<Vec<String>, String> {
        if query.is_empty() || query.len() > MAX_CATEGORY_QUERY_BYTES {
            return Err(format!(
                "the category search must be 1 to {MAX_CATEGORY_QUERY_BYTES} bytes"
            ));
        }
        self.check_cancellation()?;
        let deadline = Instant::now() + self.timeout;
        let mut session = Session {
            client: self,
            deadline,
            user: None,
        };
        let response = session.helix("GET", "/search/categories", &[("query", query)], None)?;
        let items = response
            .get("data")
            .and_then(Value::as_array)
            .ok_or("Twitch response has no category list")?;
        if items.len() > crate::obs::MAX_LISTED_NAMES {
            return Err(format!(
                "Twitch lists more than {} categories",
                crate::obs::MAX_LISTED_NAMES
            ));
        }
        let mut seen = std::collections::HashSet::new();
        let mut names = Vec::new();
        for item in items {
            if let Some(name) = item.get("name").and_then(Value::as_str)
                && crate::profile::validate_obs_name("", "", name).is_ok()
                && seen.insert(name)
            {
                names.push(name.to_owned());
            }
        }
        Ok(names)
    }

    /// Parses a 2xx reply body as JSON, mapping failures to a redacted,
    /// sanitized error.
    fn parse(&self, response: HttpResponse, what: &str) -> Result<Value, String> {
        if !(200..300).contains(&response.status) {
            return Err(self.helix_error(&response, what));
        }
        if response.body.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&response.body)
            .map_err(|_| format!("{what}: Twitch sent a reply that is not JSON"))
            .map_err(|error| self.error(error))
    }

    /// The error text for a non-2xx Helix/OAuth reply: status plus Twitch's
    /// own `message` (redacted, sanitized, cut short), or a named cause for
    /// 401 and 429.
    fn helix_error(&self, response: &HttpResponse, what: &str) -> String {
        let body = self.redact(&response.body);
        let message = serde_json::from_str::<Value>(&body)
            .ok()
            .and_then(|v| v.get("message").and_then(Value::as_str).map(str::to_owned))
            .map(|m| crate::obs::sanitize(&m))
            .filter(|m| !m.trim().is_empty());
        match response.status {
            401 => {
                if let Some(hook) = &self.rejected {
                    hook();
                }
                format!("{what}: Twitch rejected the access token (HTTP 401)")
            }
            429 => format!("{what}: Twitch rate-limited the request (HTTP 429); try again later"),
            status => match message {
                Some(message) => format!("{what}: Twitch answered HTTP {status}: {message}"),
                None => format!("{what}: Twitch answered HTTP {status}"),
            },
        }
    }
}

/// Why a token refresh failed.
#[derive(Debug)]
pub enum RefreshError {
    /// 400 or 401 with the status: the refresh token is no longer valid; sign in again.
    Rejected(u16),
    /// Anything else: the old pair is kept for a later try.
    Failed(String),
}

fn refresh_error_string(error: RefreshError) -> String {
    match error {
        RefreshError::Rejected(status) => {
            format!("the token refresh was refused with HTTP {status}; sign in again")
        }
        RefreshError::Failed(message) => message,
    }
}

/// What [`TwitchClient::probe`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TwitchStatus {
    /// The access token validated, belongs to the configured application,
    /// and `GET /helix/users` answered.
    Connected,
    /// No tokens are held (the app maps this to "sign in").
    NotSignedIn,
    /// The access token was refused and so was the refresh (revoked):
    /// sign in again.
    TokenRefused,
    /// The token is valid but was issued to a different application.
    DifferentClient,
    /// A request failed for another reason (network, timeout, bad reply).
    Failed,
}

/// The first step of the device sign-in: what the user must do.
pub struct DeviceSignIn {
    /// The secret device code the app polls with; redacted in `Debug`.
    pub device_code: TwitchToken,
    /// The short code the user types at the verification URL.
    pub user_code: String,
    /// `https://www.twitch.tv/activate` (fixed host).
    pub verification_uri: String,
    /// Seconds the code stays valid.
    pub expires_in: u32,
    /// Minimum seconds between polls.
    pub interval: u32,
}

impl fmt::Debug for DeviceSignIn {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DeviceSignIn")
            .field("device_code", &self.device_code)
            .field("user_code", &self.user_code)
            .field("verification_uri", &self.verification_uri)
            .field("expires_in", &self.expires_in)
            .field("interval", &self.interval)
            .finish()
    }
}

/// One poll of the device sign-in.
#[derive(Debug)]
pub enum DevicePoll {
    /// The user has not authorized yet.
    Pending,
    /// Poll less often.
    SlowDown,
    /// The user denied the request.
    Denied,
    /// The device code expired; start again.
    Expired,
    /// Authorized: the new tokens (kept by the app in the Keychain).
    Done {
        /// The new access token.
        access: TwitchToken,
        /// The new refresh token (Twitch rotates it on every refresh).
        refresh: TwitchToken,
        /// Seconds the access token stays valid.
        expires_in: u32,
    },
}

// ---- One action's session: deadline, user cache, refresh-once. ----

struct Session<'a> {
    client: &'a TwitchClient,
    deadline: Instant,
    /// The signed-in user's `(id, login)`, resolved once per action.
    user: Option<(String, String)>,
}

impl Session<'_> {
    fn remaining(&self) -> Result<Duration, String> {
        self.client.check_cancellation()?;
        let now = Instant::now();
        if now >= self.deadline {
            return Err("timed out waiting for Twitch".into());
        }
        Ok(self.deadline - now)
    }

    /// One raw request through the transport, inside the deadline.
    fn raw(&mut self, request: HttpRequest) -> Result<HttpResponse, String> {
        let timeout = self.remaining()?;
        if let Some(body) = &request.body
            && body.len() > MAX_BODY_BYTES
        {
            return Err(format!(
                "the request body exceeds {MAX_BODY_BYTES} bytes; nothing was sent"
            ));
        }
        self.client
            .transport
            .lock()
            .map_err(|_| "the Twitch transport lock is unavailable".to_string())?
            .call(&request, timeout)
    }

    /// A Helix call with the current access token. A 401 refreshes the
    /// token once and retries the call once; any other non-2xx status is an
    /// error naming the cause.
    fn helix(
        &mut self,
        method: &'static str,
        path: &str,
        query: &[(&str, &str)],
        body: Option<Value>,
    ) -> Result<Value, String> {
        let url = helix_url(path, query);
        let body = body.map(|value| {
            let text = serde_json::to_string(&value).unwrap_or_default();
            (text, "application/json")
        });
        let response = self.call_authed(
            method,
            &url,
            body.as_ref().map(|(text, _)| text.as_str()),
            body.as_ref().map(|(_, ct)| *ct),
        )?;
        if response.status == 401 {
            self.refresh().map_err(refresh_error_string)?;
            let response = self.call_authed(
                method,
                &url,
                body.as_ref().map(|(text, _)| text.as_str()),
                body.as_ref().map(|(_, ct)| *ct),
            )?;
            return self.client.parse(response, &format!("{method} {path}"));
        }
        self.client.parse(response, &format!("{method} {path}"))
    }

    fn call_authed(
        &mut self,
        method: &'static str,
        url: &str,
        body: Option<&str>,
        content_type: Option<&'static str>,
    ) -> Result<HttpResponse, String> {
        let tokens = self
            .client
            .tokens()
            .ok_or("Twitch is not signed in; no request was sent")?;
        self.raw(HttpRequest {
            method,
            url: url.to_owned(),
            body: body.map(str::to_owned),
            content_type,
            auth: Some(("Bearer", tokens.access.as_str().to_owned())),
        })
    }

    /// Validates the access token (`GET /oauth2/validate`, `OAuth` scheme),
    /// refreshing once on a 401, and checks the token's client id. On success
    /// returns Twitch's `expires_in` in seconds.
    fn validate(&mut self, access: &TwitchToken) -> Result<u64, TwitchStatus> {
        let response = self
            .raw(HttpRequest {
                method: "GET",
                url: format!("{OAUTH}/validate"),
                body: None,
                content_type: None,
                auth: Some(("OAuth", access.as_str().to_owned())),
            })
            .map_err(|_| TwitchStatus::Failed)?;
        let status = match response.status {
            200 => 200,
            401 => {
                if self.refresh().is_err() {
                    return Err(TwitchStatus::TokenRefused);
                }
                let tokens = self.client.tokens().ok_or(TwitchStatus::Failed)?;
                let again = self
                    .raw(HttpRequest {
                        method: "GET",
                        url: format!("{OAUTH}/validate"),
                        body: None,
                        content_type: None,
                        auth: Some(("OAuth", tokens.access.as_str().to_owned())),
                    })
                    .map_err(|_| TwitchStatus::Failed)?;
                if again.status == 401 {
                    return Err(TwitchStatus::TokenRefused);
                }
                again.status
            }
            status => status,
        };
        if status != 200 {
            return Err(TwitchStatus::Failed);
        }
        let body = self
            .client
            .parse(response, "the token validation")
            .map_err(|_| TwitchStatus::Failed)?;
        match body.get("client_id").and_then(Value::as_str) {
            Some(client_id) if client_id == self.client.client_id.as_str() => {
                Ok(body.get("expires_in").and_then(Value::as_u64).unwrap_or(0))
            }
            Some(_) => Err(TwitchStatus::DifferentClient),
            None => Err(TwitchStatus::Failed),
        }
    }

    /// Refreshes the tokens once (`POST /oauth2/token`, no client secret).
    fn refresh(&mut self) -> Result<(), RefreshError> {
        let tokens = self.client.tokens().ok_or_else(|| {
            RefreshError::Failed("Twitch is not signed in; no request was sent".into())
        })?;
        let body = form(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", tokens.refresh.as_str()),
            ("client_id", self.client.client_id.as_str()),
        ]);
        let response = self
            .raw(HttpRequest {
                method: "POST",
                url: format!("{OAUTH}/token"),
                body: Some(body),
                content_type: Some("application/x-www-form-urlencoded"),
                auth: None,
            })
            .map_err(RefreshError::Failed)?;
        if response.status == 401 || response.status == 400 {
            return Err(RefreshError::Rejected(response.status));
        }
        let body = self
            .client
            .parse(response, "the token refresh")
            .map_err(RefreshError::Failed)?;
        let access = body
            .get("access_token")
            .and_then(Value::as_str)
            .and_then(|t| TwitchToken::new(t.to_owned()).ok());
        let refresh = body
            .get("refresh_token")
            .and_then(Value::as_str)
            .and_then(|t| TwitchToken::new(t.to_owned()).ok());
        match (access, refresh) {
            (Some(access), Some(refresh)) => {
                self.client.set_tokens(access, refresh);
                Ok(())
            }
            _ => Err(RefreshError::Failed(
                "Twitch's refresh reply has no usable tokens".into(),
            )),
        }
    }

    /// The signed-in user's `(id, login)`, resolved once per action through
    /// `GET /helix/users`.
    fn user(&mut self) -> Result<&(String, String), String> {
        if self.user.is_none() {
            let response = self.helix("GET", "/users", &[], None)?;
            let first = response
                .get("data")
                .and_then(Value::as_array)
                .and_then(|data| data.first())
                .ok_or("Twitch response has no user for this token")?;
            let id = first
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty() && id.len() <= 64)
                .ok_or("Twitch response has no user id")?;
            let login = first
                .get("login")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            self.user = Some((id.to_owned(), login));
        }
        Ok(self.user.as_ref().unwrap())
    }
}

/// `path` under [`HELIX`] with `query` percent-encoded.
fn helix_url(path: &str, query: &[(&str, &str)]) -> String {
    let mut url = format!("{HELIX}{path}");
    if !query.is_empty() {
        url.push('?');
        for (index, (name, value)) in query.iter().enumerate() {
            if index > 0 {
                url.push('&');
            }
            url.push_str(&url_encode(name));
            url.push('=');
            url.push_str(&url_encode(value));
        }
    }
    url
}

/// Percent-encodes everything outside the unreserved set.
fn url_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// An `application/x-www-form-urlencoded` body from `pairs`.
fn form(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(name, value)| format!("{}={}", url_encode(name), url_encode(value)))
        .collect::<Vec<_>>()
        .join("&")
}

/// The `op`'s target for a mode that is currently `current` (`toggle` reads
/// it first: read-then-write).
fn mode_target(op: TwitchModeOp, current: Option<bool>, field: &str) -> Result<bool, String> {
    match op {
        TwitchModeOp::On => Ok(true),
        TwitchModeOp::Off => Ok(false),
        TwitchModeOp::Toggle => current
            .map(|current| !current)
            .ok_or_else(|| format!("Twitch response has no {field} to toggle")),
    }
}

/// Writes `field` (plus `extra`) with the op's target:
/// `PATCH /helix/chat/settings`. Only `toggle` reads the settings first
/// (read-then-write); `on` and `off` send their value without a read, so they
/// do not depend on the current state.
fn set_chat_mode(
    session: &mut Session<'_>,
    field: &'static str,
    op: TwitchModeOp,
    extra: Option<(&'static str, Value)>,
) -> Result<(), String> {
    let (id, _) = session.user()?.clone();
    let query = [
        ("broadcaster_id", id.as_str()),
        ("moderator_id", id.as_str()),
    ];
    let target = match op {
        TwitchModeOp::On => true,
        TwitchModeOp::Off => false,
        TwitchModeOp::Toggle => {
            let settings = session.helix("GET", "/chat/settings", &query, None)?;
            let current = settings
                .pointer(&format!("/data/0/{field}"))
                .and_then(Value::as_bool);
            mode_target(op, current, field)?
        }
    };
    let mut body = json!({ field: target });
    if let Some((name, value)) = extra {
        body[name] = value;
    }
    session.helix("PATCH", "/chat/settings", &query, Some(body))?;
    Ok(())
}

fn run_action(session: &mut Session<'_>, action: &Action) -> Result<(), String> {
    match action {
        Action::TwitchChatMessage { message } => {
            let (id, _) = session.user()?.clone();
            let response = session.helix(
                "POST",
                "/chat/messages",
                &[],
                Some(json!({
                    "broadcaster_id": id,
                    "sender_id": id,
                    "message": message,
                })),
            )?;
            match response.pointer("/data/0/is_sent").and_then(Value::as_bool) {
                Some(true) => Ok(()),
                Some(false) => Err(
                    "Twitch did not send the message (it was dropped or restricted by the channel's settings)"
                        .into(),
                ),
                None => Err("Twitch response has no send result".into()),
            }
        }
        Action::TwitchClearChat => {
            let (id, _) = session.user()?.clone();
            session.helix(
                "DELETE",
                "/moderation/chat",
                &[
                    ("broadcaster_id", id.as_str()),
                    ("moderator_id", id.as_str()),
                ],
                None,
            )?;
            Ok(())
        }
        Action::TwitchEmoteMode { op } => set_chat_mode(session, "emote_mode", *op, None),
        Action::TwitchFollowersMode {
            op,
            duration_minutes,
        } => set_chat_mode(
            session,
            "follower_mode",
            *op,
            Some(("follower_mode_duration", json!(duration_minutes))),
        ),
        Action::TwitchSlowMode {
            op,
            duration_seconds,
        } => set_chat_mode(
            session,
            "slow_mode",
            *op,
            Some(("slow_mode_wait_time", json!(duration_seconds))),
        ),
        Action::TwitchSubscriberMode { op } => set_chat_mode(session, "subscriber_mode", *op, None),
        Action::TwitchShieldMode { op } => {
            let (id, _) = session.user()?.clone();
            let query = [
                ("broadcaster_id", id.as_str()),
                ("moderator_id", id.as_str()),
            ];
            let target = match op {
                TwitchModeOp::On => true,
                TwitchModeOp::Off => false,
                TwitchModeOp::Toggle => {
                    let current = session.helix("GET", "/moderation/shield_mode", &query, None)?;
                    let active = current
                        .pointer("/data/0/is_active")
                        .and_then(Value::as_bool);
                    mode_target(*op, active, "is_active")?
                }
            };
            session.helix(
                "PUT",
                "/moderation/shield_mode",
                &query,
                Some(json!({ "is_active": target })),
            )?;
            Ok(())
        }
        Action::TwitchPlayAd { length_seconds } => {
            let (id, _) = session.user()?.clone();
            session.helix(
                "POST",
                "/channels/commercial",
                &[],
                Some(json!({ "broadcaster_id": id, "length": length_seconds })),
            )?;
            Ok(())
        }
        Action::TwitchSetStreamInfo { title, category } => {
            let (id, _) = session.user()?.clone();
            let mut body = json!({ "broadcaster_id": id, "title": title });
            if let Some(category) = category {
                let found =
                    session.helix("GET", "/search/categories", &[("query", category)], None)?;
                let items = found
                    .get("data")
                    .and_then(Value::as_array)
                    .ok_or("Twitch response has no category list")?;
                // Exact name first, then case-insensitive; a miss fails the
                // press without touching the channel.
                let picked = items
                    .iter()
                    .find(|item| {
                        item.get("name").and_then(Value::as_str) == Some(category.as_str())
                    })
                    .or_else(|| {
                        items.iter().find(|item| {
                            item.get("name")
                                .and_then(Value::as_str)
                                .is_some_and(|name| name.eq_ignore_ascii_case(category))
                        })
                    });
                let Some(item) = picked else {
                    return Err(
                        "Twitch has no category with that name; the title was not changed".into(),
                    );
                };
                let game_id = item
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty() && id.len() <= 64)
                    .ok_or("Twitch response has no category id")?;
                body["game_id"] = json!(game_id);
            }
            session.helix("PATCH", "/channels", &[], Some(body))?;
            Ok(())
        }
        Action::TwitchCreateStreamMarker { description } => {
            let (id, _) = session.user()?.clone();
            let mut body = json!({ "user_id": id });
            if let Some(description) = description {
                body["description"] = json!(description);
            }
            session.helix("POST", "/streams/markers", &[], Some(body))?;
            Ok(())
        }
        Action::TwitchCreateClip => {
            let (id, _) = session.user()?.clone();
            let response =
                session.helix("POST", "/clips", &[("broadcaster_id", id.as_str())], None)?;
            let clip = response
                .get("data")
                .and_then(Value::as_array)
                .and_then(|data| data.first())
                .ok_or("Twitch response has no clip")?;
            let clip_id = clip
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| {
                    !id.is_empty()
                        && id.len() <= 128
                        && !id.chars().any(|c| c.is_control() || c.is_whitespace())
                })
                .ok_or("Twitch response has no usable clip id")?;
            // Prefer Twitch's own edit URL when it is an https twitch.tv
            // address; otherwise build the clip page from the id.
            let url = clip
                .get("edit_url")
                .and_then(Value::as_str)
                .filter(|url| is_twitch_https_url(url))
                .map(str::to_owned)
                .unwrap_or_else(|| format!("https://clips.twitch.tv/{clip_id}/edit"));
            session.client.set_last_clip(url);
            Ok(())
        }
        Action::TwitchOpenLastClip => Err(
            "twitch_open_last_clip opens its URL through the host's open_url; no request was sent"
                .into(),
        ),
        _ => Err("this action does not talk to Twitch; no action was taken".into()),
    }
}

/// Whether `url` is an `https://` URL on a twitch.tv host, short and free
/// of control characters: the only kind of clip URL remembered.
fn is_twitch_https_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    (host == "twitch.tv" || host == "clips.twitch.tv" || host.ends_with(".twitch.tv"))
        && url.len() <= MAX_CLIP_URL_BYTES
        && !url.chars().any(|c| c.is_control() || c.is_whitespace())
}

// ---- Tests: a scripted transport. ----

#[cfg(test)]
pub(crate) mod tests_support {
    use super::*;
    use std::collections::VecDeque;

    /// What the fake transport saw of one request (never the token).
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub(crate) struct Seen {
        pub(crate) method: &'static str,
        pub(crate) url: String,
        pub(crate) body: Option<String>,
        pub(crate) auth_scheme: Option<&'static str>,
        pub(crate) content_type: Option<&'static str>,
    }

    /// One canned reply, or a transport failure.
    #[derive(Clone)]
    pub(crate) enum Reply {
        Status(u16, String),
        Fail(String),
    }

    /// A transport that answers each request with the next reply and
    /// records what it saw.
    pub(crate) struct FakeTransport {
        pub(crate) replies: VecDeque<Reply>,
        pub(crate) seen: Vec<Seen>,
    }

    impl FakeTransport {
        pub(crate) fn new(replies: Vec<Reply>) -> Self {
            Self {
                replies: replies.into(),
                seen: Vec::new(),
            }
        }
    }

    impl Transport for FakeTransport {
        fn call(
            &mut self,
            request: &HttpRequest,
            _timeout: Duration,
        ) -> Result<HttpResponse, String> {
            self.seen.push(Seen {
                method: request.method,
                url: request.url.clone(),
                body: request.body.clone(),
                auth_scheme: request.auth.as_ref().map(|(scheme, _)| *scheme),
                content_type: request.content_type,
            });
            match self.replies.pop_front() {
                Some(Reply::Status(status, body)) => Ok(HttpResponse { status, body }),
                Some(Reply::Fail(message)) => Err(message),
                None => Err("the fake transport ran out of replies".into()),
            }
        }
    }

    /// Lets a test share one recording fake behind the client's trait object.
    pub(crate) struct SharedTransport(pub(crate) Arc<Mutex<FakeTransport>>);

    impl Transport for SharedTransport {
        fn call(
            &mut self,
            request: &HttpRequest,
            timeout: Duration,
        ) -> Result<HttpResponse, String> {
            self.0.lock().unwrap().call(request, timeout)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::tests_support::{FakeTransport, Reply, Seen, SharedTransport};
    use super::*;

    const CLIENT_ID: &str = "abc123def456ghi789jkl012mno345pq";
    const ACCESS: &str = "access-token-s3cret-0123456789";
    const REFRESH: &str = "refresh-token-s3cret-9876543210";
    const USER: &str =
        r#"{"data":[{"id":"141981764","login":"twitchdev","display_name":"TwitchDev"}]}"#;

    fn make_client(replies: Vec<Reply>) -> (TwitchClient, Arc<Mutex<FakeTransport>>) {
        let transport = Arc::new(Mutex::new(FakeTransport::new(replies)));
        let client = TwitchClient::with_transport(
            TwitchClientId::new(CLIENT_ID.into()).unwrap(),
            Some((
                TwitchToken::new(ACCESS.into()).unwrap(),
                TwitchToken::new(REFRESH.into()).unwrap(),
            )),
            Box::new(SharedTransport(Arc::clone(&transport))),
        );
        (client, transport)
    }

    fn seen_of(transport: &Arc<Mutex<FakeTransport>>) -> Vec<Seen> {
        transport.lock().unwrap().seen.clone()
    }

    fn ok(body: &str) -> Reply {
        Reply::Status(200, body.to_string())
    }

    fn status(code: u16, body: &str) -> Reply {
        Reply::Status(code, body.to_string())
    }

    fn assert_no_secret(text: &str) {
        assert!(!text.contains(ACCESS), "access token leaked: {text}");
        assert!(!text.contains(REFRESH), "refresh token leaked: {text}");
        assert!(!text.contains("s3cret"), "token leaked: {text}");
    }

    #[test]
    fn client_id_is_bounded_and_alphanumeric() {
        assert!(TwitchClientId::new(CLIENT_ID.into()).is_ok());
        assert_eq!(
            TwitchClientId::parse(CLIENT_ID).unwrap().to_string(),
            CLIENT_ID
        );
        for bad in [
            "",
            &"x".repeat(MAX_CLIENT_ID_BYTES + 1),
            "abc def",
            "abc;rm",
            "twitch.tv/x",
        ] {
            let error = TwitchClientId::new(bad.to_string()).unwrap_err();
            assert!(error.contains("Twitch client id"), "{error}");
            assert!(!error.contains("rm"), "{error}");
        }
    }

    #[test]
    fn tokens_are_bounded_and_read_from_stdin_lines() {
        assert!(TwitchToken::new(String::new()).is_err());
        assert!(TwitchToken::new("x".repeat(MAX_TOKEN_BYTES)).is_ok());
        let error = TwitchToken::new("x".repeat(MAX_TOKEN_BYTES + 1)).unwrap_err();
        assert!(!error.contains("xxx"), "{error}");
        assert!(TwitchToken::new("a\nb".into()).is_err());
        let token = TwitchToken::new(ACCESS.into()).unwrap();
        assert_eq!(format!("{token:?}"), "TwitchToken(<redacted>)");
        assert_eq!(token.stdin_line(), format!("{ACCESS}\n").into_bytes());
        // Four secrets share one stdin: each read takes exactly its own line.
        let mut stdin = std::io::BufReader::new(
            &b"obs-password\nstreamlabs-token\naccess-token-s3cret\nrefresh-token-s3cret\nrest"[..],
        );
        crate::obs::ObsPassword::read_line(&mut stdin).unwrap();
        crate::streamlabs::StreamlabsToken::read_line(&mut stdin).unwrap();
        assert_eq!(
            TwitchToken::read_line(&mut stdin).unwrap(),
            TwitchToken::new("access-token-s3cret".into()).unwrap()
        );
        assert_eq!(
            TwitchToken::read_line(&mut stdin).unwrap(),
            TwitchToken::new("refresh-token-s3cret".into()).unwrap()
        );
        let mut rest = String::new();
        std::io::Read::read_to_string(&mut stdin, &mut rest).unwrap();
        assert_eq!(rest, "rest");
    }

    #[test]
    fn curl_config_keeps_the_token_off_argv_and_escapes_the_body() {
        let request = HttpRequest {
            method: "POST",
            url: format!("{HELIX}/chat/messages"),
            body: Some(r#"{"message":"say \"hi\"\now"}"#.to_string()),
            content_type: Some("application/json"),
            auth: Some(("Bearer", ACCESS.to_string())),
        };
        let config = curl_config(&request, CLIENT_ID, Duration::from_secs(8));
        assert!(config.contains("url = \"https://api.twitch.tv/helix/chat/messages\"\n"));
        assert!(config.contains("request = \"POST\"\n"));
        assert!(config.contains(&format!("header = \"Client-Id: {CLIENT_ID}\"\n")));
        assert!(config.contains(&format!("header = \"Authorization: Bearer {ACCESS}\"\n")));
        assert!(config.contains("header = \"Content-Type: application/json\"\n"));
        let body = r#"{"message":"say \"hi\"\now"}"#;
        assert!(config.contains(&format!("data = \"{}\"\n", config_escape(body))));
        assert!(config.contains("noproxy = \"*\"\n"));
        assert!(config.contains("connect-timeout = 3\n"));
        assert!(config.contains("max-time = 9\n"));
        assert_eq!(config_escape("a\"b\\c"), "a\\\"b\\\\c");
    }

    #[test]
    fn url_and_form_encoding_are_strict() {
        assert_eq!(url_encode("Just Chatting"), "Just%20Chatting");
        assert_eq!(url_encode("a/b?c=d&e"), "a%2Fb%3Fc%3Dd%26e");
        assert_eq!(url_encode("100%_ok-.~"), "100%25_ok-.~");
        assert_eq!(
            form(&[("grant_type", DEVICE_GRANT), ("scope", "a b&c")]),
            format!("grant_type={}&scope=a%20b%26c", url_encode(DEVICE_GRANT))
        );
        assert_eq!(
            helix_url(
                "/moderation/chat",
                &[("broadcaster_id", "1"), ("moderator_id", "1")]
            ),
            format!("{HELIX}/moderation/chat?broadcaster_id=1&moderator_id=1")
        );
    }

    #[test]
    fn chat_message_posts_to_helix_with_both_ids_the_signed_in_user() {
        let (client, transport) = make_client(vec![
            ok(USER),
            ok(r#"{"data":[{"message_id":"m1","is_sent":true}]}"#),
        ]);
        client
            .run(&Action::TwitchChatMessage {
                message: "Hello, world!".into(),
            })
            .unwrap();
        let seen = seen_of(&transport);
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[0].method, "GET");
        assert_eq!(seen[0].url, format!("{HELIX}/users"));
        assert_eq!(seen[0].auth_scheme, Some("Bearer"));
        assert_eq!(seen[1].method, "POST");
        assert_eq!(seen[1].url, format!("{HELIX}/chat/messages"));
        assert_eq!(
            seen[1].body.as_deref(),
            Some(
                r#"{"broadcaster_id":"141981764","message":"Hello, world!","sender_id":"141981764"}"#
            )
        );
        assert_eq!(seen[1].content_type, Some("application/json"));
    }

    #[test]
    fn a_message_twitch_dropped_is_an_error() {
        let (client, _) = make_client(vec![
            ok(USER),
            ok(r#"{"data":[{"message_id":"","is_sent":false}]}"#),
        ]);
        let error = client
            .run(&Action::TwitchChatMessage {
                message: "hi".into(),
            })
            .unwrap_err();
        assert!(error.contains("did not send"), "{error}");
        assert_no_secret(&error);
    }

    #[test]
    fn clear_chat_deletes_without_a_message_id() {
        let (client, transport) = make_client(vec![ok(USER), status(204, "")]);
        client.run(&Action::TwitchClearChat).unwrap();
        let seen = seen_of(&transport);
        assert_eq!(seen[1].method, "DELETE");
        assert_eq!(
            seen[1].url,
            format!("{HELIX}/moderation/chat?broadcaster_id=141981764&moderator_id=141981764")
        );
        assert_eq!(seen[1].body, None);
    }

    #[test]
    fn chat_modes_read_then_write_and_on_off_never_read() {
        let settings = |field: &str, value: bool| {
            ok(&format!(
                r#"{{"data":[{{"broadcaster_id":"141981764","moderator_id":"141981764","{field}":{value},"follower_mode_duration":30,"slow_mode_wait_time":30}}]}}"#
            ))
        };
        let write = status(200, r#"{"data":[{}]}"#);
        // toggle flips what the read saw.
        let (client, transport) =
            make_client(vec![ok(USER), settings("emote_mode", false), write.clone()]);
        client
            .run(&Action::TwitchEmoteMode {
                op: TwitchModeOp::Toggle,
            })
            .unwrap();
        let seen = seen_of(&transport);
        assert_eq!(seen[1].method, "GET");
        assert_eq!(
            seen[1].url,
            format!("{HELIX}/chat/settings?broadcaster_id=141981764&moderator_id=141981764")
        );
        assert_eq!(seen[2].method, "PATCH");
        assert_eq!(seen[2].body.as_deref(), Some(r#"{"emote_mode":true}"#));

        // followers sends the duration with every call, on and off.
        for (op, expected) in [
            (
                TwitchModeOp::On,
                r#"{"follower_mode":true,"follower_mode_duration":60}"#,
            ),
            (
                TwitchModeOp::Off,
                r#"{"follower_mode":false,"follower_mode_duration":60}"#,
            ),
        ] {
            let (client, transport) = make_client(vec![ok(USER), write.clone()]);
            client
                .run(&Action::TwitchFollowersMode {
                    op,
                    duration_minutes: 60,
                })
                .unwrap();
            let seen = seen_of(&transport);
            assert_eq!(seen.len(), 2, "on/off do not read first");
            assert_eq!(seen[1].body.as_deref(), Some(expected));
        }
        // slow toggle reads slow_mode and writes the wait time.
        let (client, transport) =
            make_client(vec![ok(USER), settings("slow_mode", true), write.clone()]);
        client
            .run(&Action::TwitchSlowMode {
                op: TwitchModeOp::Toggle,
                duration_seconds: 10,
            })
            .unwrap();
        let seen = seen_of(&transport);
        assert_eq!(
            seen[2].body.as_deref(),
            Some(r#"{"slow_mode":false,"slow_mode_wait_time":10}"#)
        );
        // A read without the field fails before any write.
        let (client, transport) = make_client(vec![ok(USER), ok(r#"{"data":[{}]}"#)]);
        let error = client
            .run(&Action::TwitchSubscriberMode {
                op: TwitchModeOp::Toggle,
            })
            .unwrap_err();
        assert!(error.contains("no subscriber_mode"), "{error}");
        assert_eq!(seen_of(&transport).len(), 2, "no PATCH after a broken read");
    }

    #[test]
    fn shield_mode_reads_is_active_then_puts_the_opposite() {
        let (client, transport) = make_client(vec![
            ok(USER),
            ok(r#"{"data":[{"is_active":false,"moderator_id":"1"}]}"#),
            status(200, r#"{"data":[{"is_active":true}]}"#),
        ]);
        client
            .run(&Action::TwitchShieldMode {
                op: TwitchModeOp::Toggle,
            })
            .unwrap();
        let seen = seen_of(&transport);
        assert_eq!(seen[1].method, "GET");
        assert_eq!(
            seen[1].url,
            format!(
                "{HELIX}/moderation/shield_mode?broadcaster_id=141981764&moderator_id=141981764"
            )
        );
        assert_eq!(seen[2].method, "PUT");
        assert_eq!(seen[2].body.as_deref(), Some(r#"{"is_active":true}"#));
        // on/off skip the read.
        let (client, transport) = make_client(vec![ok(USER), status(200, r#"{"data":[{}]}"#)]);
        client
            .run(&Action::TwitchShieldMode {
                op: TwitchModeOp::Off,
            })
            .unwrap();
        let seen = seen_of(&transport);
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[1].body.as_deref(), Some(r#"{"is_active":false}"#));
    }

    #[test]
    fn play_ad_posts_the_commercial_and_an_offline_channel_is_an_error() {
        let (client, transport) = make_client(vec![
            ok(USER),
            ok(r#"{"data":[{"length":60,"message":"midroll","retry_after":0}]}"#),
        ]);
        client
            .run(&Action::TwitchPlayAd { length_seconds: 60 })
            .unwrap();
        let seen = seen_of(&transport);
        assert_eq!(seen[1].method, "POST");
        assert_eq!(seen[1].url, format!("{HELIX}/channels/commercial"));
        assert_eq!(
            seen[1].body.as_deref(),
            Some(r#"{"broadcaster_id":"141981764","length":60}"#)
        );
        let (client, _) = make_client(vec![
            ok(USER),
            status(
                400,
                r#"{"error":"Bad Request","status":400,"message":"The broadcaster is not live"}"#,
            ),
        ]);
        let error = client
            .run(&Action::TwitchPlayAd { length_seconds: 30 })
            .unwrap_err();
        assert!(error.contains("HTTP 400"), "{error}");
        assert!(error.contains("not live"), "{error}");
        assert_no_secret(&error);
    }

    #[test]
    fn rate_limit_is_an_action_error() {
        let (client, _) = make_client(vec![
            ok(USER),
            status(
                429,
                r#"{"error":"Too Many Requests","status":429,"message":"rate limited"}"#,
            ),
        ]);
        let error = client.run(&Action::TwitchClearChat).unwrap_err();
        assert!(error.contains("rate-limited"), "{error}");
        assert_no_secret(&error);
    }

    #[test]
    fn a_401_refreshes_once_and_retries_once() {
        let (client, transport) = make_client(vec![
            ok(USER),
            status(
                401,
                r#"{"error":"Unauthorized","status":401,"message":"Invalid OAuth token"}"#,
            ),
            ok(
                r#"{"access_token":"new-access","refresh_token":"new-refresh","expires_in":14820,"token_type":"bearer"}"#,
            ),
            status(204, ""),
        ]);
        client.run(&Action::TwitchClearChat).unwrap();
        let seen = seen_of(&transport);
        let methods: Vec<(&'static str, String)> =
            seen.iter().map(|s| (s.method, s.url.clone())).collect();
        assert_eq!(
            methods,
            [
                ("GET", format!("{HELIX}/users")),
                (
                    "DELETE",
                    format!(
                        "{HELIX}/moderation/chat?broadcaster_id=141981764&moderator_id=141981764"
                    )
                ),
                ("POST", format!("{OAUTH}/token")),
                (
                    "DELETE",
                    format!(
                        "{HELIX}/moderation/chat?broadcaster_id=141981764&moderator_id=141981764"
                    )
                ),
            ]
        );
        assert_eq!(
            seen[2].auth_scheme, None,
            "the refresh call is not authenticated"
        );
        assert_eq!(
            seen[2].body.as_deref(),
            Some(
                format!(
                    "grant_type=refresh_token&refresh_token={}&client_id={}",
                    url_encode(REFRESH),
                    CLIENT_ID
                )
                .as_str()
            )
        );
        assert_eq!(
            seen[2].content_type,
            Some("application/x-www-form-urlencoded")
        );
        assert_eq!(seen[3].auth_scheme, Some("Bearer"));
        assert_eq!(
            client.tokens().unwrap().access,
            TwitchToken::new("new-access".into()).unwrap()
        );
    }

    #[test]
    fn a_failed_refresh_is_an_action_error_and_never_echoes_tokens() {
        let (client, transport) = make_client(vec![
            ok(USER),
            status(
                401,
                r#"{"error":"Unauthorized","status":401,"message":"Invalid OAuth token access-token-s3cret-0123456789"}"#,
            ),
            status(
                401,
                r#"{"error":"Unauthorized","status":401,"message":"Invalid refresh token refresh-token-s3cret-9876543210"}"#,
            ),
        ]);
        let error = client.run(&Action::TwitchClearChat).unwrap_err();
        assert!(error.contains("refresh"), "{error}");
        assert!(error.contains("HTTP 401"), "{error}");
        assert_no_secret(&error);
        assert_eq!(
            seen_of(&transport).len(),
            3,
            "no retry after a failed refresh"
        );
    }

    #[test]
    fn set_stream_info_resolves_the_category_by_name_then_patches_the_channel() {
        let (client, transport) = make_client(vec![
            ok(USER),
            ok(r#"{"data":[{"id":"509658","name":"Just Chatting","box_art_url":"x"}]}"#),
            ok(""),
        ]);
        client
            .run(&Action::TwitchSetStreamInfo {
                title: "Late stream".into(),
                category: Some("Just Chatting".into()),
            })
            .unwrap();
        let seen = seen_of(&transport);
        assert_eq!(
            seen[1].url,
            format!("{HELIX}/search/categories?query=Just%20Chatting")
        );
        assert_eq!(seen[2].method, "PATCH");
        assert_eq!(seen[2].url, format!("{HELIX}/channels"));
        assert_eq!(
            seen[2].body.as_deref(),
            Some(r#"{"broadcaster_id":"141981764","game_id":"509658","title":"Late stream"}"#)
        );
        // Title only: no category call.
        let (client, transport) = make_client(vec![ok(USER), ok("")]);
        client
            .run(&Action::TwitchSetStreamInfo {
                title: "Only title".into(),
                category: None,
            })
            .unwrap();
        let seen = seen_of(&transport);
        assert_eq!(seen.len(), 2);
        assert_eq!(
            seen[1].body.as_deref(),
            Some(r#"{"broadcaster_id":"141981764","title":"Only title"}"#)
        );
        // An unknown category fails before the PATCH.
        let (client, transport) = make_client(vec![
            ok(USER),
            ok(r#"{"data":[{"id":"1","name":"Chess"}]}"#),
        ]);
        let error = client
            .run(&Action::TwitchSetStreamInfo {
                title: "Nope".into(),
                category: Some("No such game".into()),
            })
            .unwrap_err();
        assert!(error.contains("no category with that name"), "{error}");
        assert!(!error.contains("No such game"), "{error}");
        assert_eq!(seen_of(&transport).len(), 2, "the channel was not patched");
    }

    #[test]
    fn marker_and_clip_post_and_the_clip_id_is_remembered() {
        let (client, transport) = make_client(vec![
            ok(USER),
            ok(r#"{"data":[{"id":"m1","created_at":"x","position":12}]}"#),
        ]);
        client
            .run(&Action::TwitchCreateStreamMarker {
                description: Some("killer retort".into()),
            })
            .unwrap();
        let seen = seen_of(&transport);
        assert_eq!(seen[1].url, format!("{HELIX}/streams/markers"));
        assert_eq!(
            seen[1].body.as_deref(),
            Some(r#"{"description":"killer retort","user_id":"141981764"}"#)
        );

        let (client, transport) = make_client(vec![
            ok(USER),
            ok(
                r#"{"data":[{"id":"AgreeableSnappyClip-xyz","edit_url":"https://clips.twitch.tv/AgreeableSnappyClip-xyz/edit"}]}"#,
            ),
        ]);
        assert_eq!(client.last_clip_url(), None);
        client.run(&Action::TwitchCreateClip).unwrap();
        let seen = seen_of(&transport);
        assert_eq!(
            seen[1].url,
            format!("{HELIX}/clips?broadcaster_id=141981764")
        );
        assert_eq!(
            client.last_clip_url().as_deref(),
            Some("https://clips.twitch.tv/AgreeableSnappyClip-xyz/edit")
        );
        // Without a usable edit_url the clip page is built from the id.
        let (client, _) = make_client(vec![
            ok(USER),
            ok(r#"{"data":[{"id":"SomeClip123","edit_url":"http://evil.example/x"}]}"#),
        ]);
        client.run(&Action::TwitchCreateClip).unwrap();
        assert_eq!(
            client.last_clip_url().as_deref(),
            Some("https://clips.twitch.tv/SomeClip123/edit")
        );
        // A clip while offline is an error and remembers nothing.
        let (client, _) = make_client(vec![
            ok(USER),
            status(
                400,
                r#"{"error":"Bad Request","status":400,"message":"cannot create clip, not live"}"#,
            ),
        ]);
        let error = client.run(&Action::TwitchCreateClip).unwrap_err();
        assert!(
            error.contains("not live") || error.contains("HTTP 400"),
            "{error}"
        );
        assert_eq!(client.last_clip_url(), None);
    }

    #[test]
    fn open_last_clip_never_sends_a_request() {
        let (client, transport) = make_client(vec![]);
        let error = client.run(&Action::TwitchOpenLastClip).unwrap_err();
        assert!(error.contains("open_url"), "{error}");
        assert!(seen_of(&transport).is_empty());
    }

    #[test]
    fn non_twitch_actions_never_touch_the_transport() {
        let (client, transport) = make_client(vec![]);
        for action in [
            Action::ToggleMute,
            Action::ObsTransition,
            Action::StreamlabsRecord,
            Action::MultiAction {
                actions: vec![Action::ToggleMute, Action::TwitchClearChat],
            },
        ] {
            let error = client.run(&action).unwrap_err();
            assert!(error.contains("does not talk to Twitch"), "{error}");
        }
        assert!(seen_of(&transport).is_empty());
        let flag = Arc::new(AtomicBool::new(true));
        let error = client
            .with_cancellation(flag)
            .run(&Action::TwitchClearChat)
            .unwrap_err();
        assert!(error.contains("cancelled"), "{error}");
        assert!(seen_of(&transport).is_empty());
    }

    #[test]
    fn a_disabled_client_sends_nothing_and_every_clone_is_disabled() {
        let (client, transport) = make_client(vec![]);
        let clone = client.clone();
        client.disable();
        assert!(clone.is_disabled());
        let error = clone.run(&Action::TwitchClearChat).unwrap_err();
        assert!(error.contains("turned off or signed out"), "{error}");
        assert!(seen_of(&transport).is_empty());
    }

    #[test]
    fn probe_validates_reads_the_user_and_names_each_state() {
        // Connected: validate 200 with the configured client id, then /users.
        let (client, transport) = make_client(vec![
            ok(&format!(
                r#"{{"client_id":"{CLIENT_ID}","login":"twitchdev","scopes":["user:write:chat"],"user_id":"141981764","expires_in":5520838}}"#
            )),
            ok(USER),
        ]);
        assert_eq!(client.probe(), TwitchStatus::Connected);
        let seen = seen_of(&transport);
        assert_eq!(seen[0].url, format!("{OAUTH}/validate"));
        assert_eq!(
            seen[0].auth_scheme,
            Some("OAuth"),
            "validate uses the OAuth scheme"
        );
        assert_eq!(seen[1].url, format!("{HELIX}/users"));

        // Token refused: 401, refresh 401.
        let (client, _) = make_client(vec![
            status(401, r#"{"message":"Invalid OAuth token"}"#),
            status(
                401,
                r#"{"error":"Unauthorized","status":401,"message":"Invalid refresh token"}"#,
            ),
        ]);
        assert_eq!(client.probe(), TwitchStatus::TokenRefused);

        // Valid token, wrong application.
        let (client, _) = make_client(vec![ok(
            r#"{"client_id":"someoneelsesapp","login":"x","user_id":"1","expires_in":10}"#,
        )]);
        assert_eq!(client.probe(), TwitchStatus::DifferentClient);

        // Network failure.
        let (client, _) = make_client(vec![Reply::Fail(
            "curl: (6) Could not resolve host: api.twitch.tv".to_string(),
        )]);
        assert_eq!(client.probe(), TwitchStatus::Failed);

        // No tokens at all.
        let client = TwitchClient::with_transport(
            TwitchClientId::new(CLIENT_ID.into()).unwrap(),
            None,
            Box::new(FakeTransport::new(vec![])),
        );
        assert_eq!(client.probe(), TwitchStatus::NotSignedIn);
    }

    #[test]
    fn device_sign_in_starts_and_polls_without_tokens() {
        let transport = Arc::new(Mutex::new(FakeTransport::new(vec![
            ok(
                r#"{"device_code":"dc-s3cret","user_code":"ABCD-1234","verification_uri":"https://www.twitch.tv/activate","expires_in":1800,"interval":5}"#,
            ),
            status(
                400,
                r#"{"error":"authorization_pending","message":"pending","status":400}"#,
            ),
            ok(
                r#"{"access_token":"new-access","refresh_token":"new-refresh","expires_in":14820,"scope":["user:write:chat"],"token_type":"bearer"}"#,
            ),
        ])));
        let client = TwitchClient::with_transport(
            TwitchClientId::new(CLIENT_ID.into()).unwrap(),
            None,
            Box::new(SharedTransport(Arc::clone(&transport))),
        );
        let sign_in = client.start_device_sign_in().unwrap();
        assert_eq!(sign_in.user_code, "ABCD-1234");
        assert_eq!(sign_in.verification_uri, "https://www.twitch.tv/activate");
        assert_eq!(sign_in.expires_in, 1800);
        assert_eq!(sign_in.interval, 5);
        assert_no_secret(&format!("{sign_in:?}"));
        assert!(matches!(
            client.poll_device_sign_in(&sign_in.device_code).unwrap(),
            DevicePoll::Pending
        ));
        match client.poll_device_sign_in(&sign_in.device_code).unwrap() {
            DevicePoll::Done {
                access,
                refresh,
                expires_in,
            } => {
                assert_eq!(access, TwitchToken::new("new-access".into()).unwrap());
                assert_eq!(refresh, TwitchToken::new("new-refresh".into()).unwrap());
                assert_eq!(expires_in, 14820);
            }
            other => panic!("{other:?}"),
        }
        // The start call is a form post to the device endpoint, unauthenticated.
        let seen = seen_of(&transport);
        assert_eq!(seen[0].method, "POST");
        assert_eq!(seen[0].url, format!("{OAUTH}/device/code"));
        assert_eq!(seen[0].auth_scheme, None);
        assert_eq!(
            seen[0].body.as_deref(),
            Some(format!("client_id={CLIENT_ID}&scope={}", url_encode(SIGN_IN_SCOPES)).as_str())
        );
        // The poll carries the device code in the form body, never in argv.
        assert!(
            seen[1]
                .body
                .as_deref()
                .unwrap()
                .contains("device_code=dc-s3cret")
        );
    }

    #[test]
    fn list_categories_encodes_the_query_and_filters_names() {
        let (client, transport) = make_client(vec![ok(
            r#"{"data":[{"id":"1","name":"Just Chatting"},{"id":"2","name":"Just Chatting"},{"id":"3","name":"Bad\nname"},{"id":"4","name":"Chess"}]}"#,
        )]);
        let names = client.list_categories("just chat").unwrap();
        assert_eq!(names, ["Just Chatting", "Chess"]);
        assert_eq!(
            seen_of(&transport)[0].url,
            format!("{HELIX}/search/categories?query=just%20chat")
        );
        assert!(client.list_categories("").is_err());
        assert!(
            client
                .list_categories(&"x".repeat(MAX_CATEGORY_QUERY_BYTES + 1))
                .is_err()
        );
    }

    #[test]
    fn errors_redact_tokens_and_sanitize_server_text() {
        let (client, _) = make_client(vec![
            ok(USER),
            status(
                403,
                "{\"error\":\"Forbidden\",\"status\":403,\"message\":\"missing scope access-token-s3cret-0123456789\\n\u{200b}bad\"}",
            ),
        ]);
        let error = client.run(&Action::TwitchClearChat).unwrap_err();
        assert_no_secret(&error);
        assert!(error.contains("HTTP 403"), "{error}");
        assert!(!error.contains('\n'), "{error}");
        assert!(error.starts_with("Twitch: "), "{error}");
        assert!(!format!("{client:?}").contains("s3cret"));
    }

    #[test]
    fn the_body_limit_stops_a_request_before_it_is_sent() {
        let (client, transport) = make_client(vec![]);
        let big = "x".repeat(MAX_BODY_BYTES + 1);
        let deadline = Instant::now() + Duration::from_secs(1);
        let mut session = Session {
            client: &client,
            deadline,
            user: None,
        };
        let error = session
            .raw(HttpRequest {
                method: "POST",
                url: format!("{HELIX}/x"),
                body: Some(big),
                content_type: Some("application/json"),
                auth: None,
            })
            .unwrap_err();
        assert!(error.contains("exceeds"), "{error}");
        assert!(seen_of(&transport).is_empty());
    }
}
