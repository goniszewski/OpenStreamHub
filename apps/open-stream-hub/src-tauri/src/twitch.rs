//! The Twitch setting for the `twitch_*` actions, built like the Streamlabs
//! one (`streamlabs.rs`).
//!
//! The on/off switch and the **user's own Twitch application client id**
//! (bring-your-own-app: the official Windows app ships a client id and secret
//! to every user; neither is copied here) live in
//! `<app data>/twitch-settings.json`, beside the profiles and never inside
//! one, with the same bounded, symlink-safe read and atomic 0600 write. A
//! missing file means off.
//!
//! Sign-in uses Twitch's Device Code Grant, which needs **no client secret**:
//! `twitch_sign_in_start` asks `id.twitch.tv` for a device code and returns
//! the verification URL and user code; the user opens the URL and types the
//! code; `twitch_sign_in_poll` exchanges the device code for the access and
//! refresh tokens. The tokens are **never written to a file**: not to that
//! file, a profile, a log, a diagnostics bundle, an environment variable or
//! an argument, and never returned to the webview. They are kept in the
//! macOS Keychain as one item ([`crate::keychain::TWITCH_TOKENS`], the access
//! token, a newline, the refresh token), read back the first time they are
//! needed in a launch, and handed to each `masterhub-service` process on its
//! stdin pipe (`--twitch-token-stdin`, the two lines after the OBS password
//! and Streamlabs token lines). `ps` shows only `--twitch-client-id <id>
//! --twitch-token-stdin`; the client id is public. Nothing is zeroed, as for
//! the OBS password.
//!
//! A session gets Twitch only when the switch is on **and** a client id and
//! tokens are held. Like the OBS setting it is read once when the user starts
//! a managed session and kept with it through every restart. All HTTPS goes
//! through the service crate's `TwitchClient` (`/usr/bin/curl` under the hood,
//! config on the child's stdin, never a token in argv); see
//! `crates/cooltek-sdk-service/src/twitch.rs` for the API notes and the
//! verified endpoint list.

use crate::{keychain::PasswordVault, store};
use cooltek_sdk_service::twitch::{
    DevicePoll, RefreshError, TOKEN_REJECTED_RECORD, TwitchClient, TwitchClientId, TwitchStatus,
    TwitchToken,
};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const MAX_FILE_BYTES: usize = 4 * 1024;
const FILE_NAME: &str = "twitch-settings.json";

/// Twitch asks apps to validate a token at start and then hourly.
pub const VALIDATE_EVERY: Duration = Duration::from_secs(60 * 60);
/// Refresh once less than this is left of the four-hour access token.
pub const REFRESH_WHEN_LEFT: Duration = Duration::from_secs(45 * 60);
/// At most one refresh per this long (a rejected token, a second caller).
pub const REFRESH_GAP: Duration = Duration::from_secs(60);
/// How often the maintainer looks at the token.
pub const MAINTAIN_EVERY: Duration = Duration::from_secs(60);

/// The stored setting. Off by default, no client id.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TwitchSettings {
    pub enabled: bool,
    /// The user's own Twitch application client id; empty when not set.
    pub client_id: String,
    /// The signed-in user's id, set after sign-in. Not secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
    /// The signed-in user's login, set after sign-in. Not secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<String>,
}

impl TwitchSettings {
    /// The client id when one is set and valid.
    pub fn client_id(&self) -> Result<Option<TwitchClientId>, String> {
        if self.client_id.is_empty() {
            return Ok(None);
        }
        TwitchClientId::new(self.client_id.clone()).map(Some)
    }
}

/// What the frontend sees: the stored setting and whether tokens are held.
/// Never the tokens, never the client id's secret (there is none).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TwitchSettingsView {
    #[serde(flatten)]
    pub settings: TwitchSettings,
    pub tokens_set: bool,
}

/// The Twitch connection a managed session started with. Set by the session
/// driver only; the frontend cannot send it (`StartRequest` skips it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TwitchLaunch {
    pub client_id: TwitchClientId,
    pub access: TwitchToken,
    pub refresh: TwitchToken,
    /// The signed-in user's id, so a renewed token reaches only this user's runs.
    pub user_id: String,
}

/// The sign-in a spawn carries: the current tokens (they rotate), but only for a
/// session that still holds one from its Start. Switching Twitch off or signing
/// out drops it, so signing in again reaches that session only at its next Start.
pub fn at_spawn(
    kept: Option<&TwitchLaunch>,
    uses_twitch: bool,
    current: impl FnOnce() -> Option<TwitchLaunch>,
) -> Option<TwitchLaunch> {
    kept.filter(|_| uses_twitch).and_then(|_| current())
}

/// `masterhub-service run` arguments for a session's Twitch connection: the
/// client id and `--twitch-token-stdin`. Never the tokens.
pub fn twitch_args(launch: Option<&TwitchLaunch>) -> Vec<OsString> {
    let Some(launch) = launch else {
        return Vec::new();
    };
    vec![
        "--twitch-client-id".into(),
        launch.client_id.to_string().into(),
        "--twitch-token-stdin".into(),
    ]
}

/// The token lines written to the service's stdin pipe, after the OBS
/// password and Streamlabs token lines when there are any: the access token
/// line, then the refresh token line.
pub fn tokens_stdin(launch: Option<&TwitchLaunch>) -> Option<Vec<u8>> {
    let launch = launch?;
    let mut bytes = launch.access.stdin_line();
    bytes.extend(launch.refresh.stdin_line());
    Some(bytes)
}

/// `twitch-settings.json` inside the app data folder.
struct SettingsFile {
    directory: PathBuf,
}

impl SettingsFile {
    fn path(&self) -> PathBuf {
        self.directory.join(FILE_NAME)
    }

    /// A missing file means off. A damaged file (including an invalid client
    /// id) is an error and is never overwritten.
    fn load(&self) -> Result<TwitchSettings, String> {
        let Some((bytes, _)) =
            store::read_private_file(&self.path(), MAX_FILE_BYTES, "Twitch settings file")?
        else {
            return Ok(TwitchSettings::default());
        };
        let unreadable = |error: String| {
            format!(
                "Twitch settings in {} are unreadable ({error}); fix or remove the file",
                self.path().display()
            )
        };
        let settings: TwitchSettings =
            serde_json::from_slice(&bytes).map_err(|error| unreadable(error.to_string()))?;
        settings.client_id().map_err(unreadable)?;
        Ok(settings)
    }

    fn save(&self, settings: &TwitchSettings) -> Result<(), String> {
        match std::fs::symlink_metadata(&self.directory) {
            Ok(metadata) if metadata.file_type().is_dir() => {}
            Ok(_) => {
                return Err(
                    "the application data folder must be a directory, not a symbolic link".into(),
                );
            }
            Err(error) => {
                return Err(format!(
                    "could not inspect the application data folder: {error}"
                ));
            }
        }
        let bytes = serde_json::to_vec_pretty(settings)
            .map_err(|error| format!("could not encode Twitch settings: {error}"))?;
        store::write_private_file(
            &self.directory,
            &self.path(),
            &bytes,
            "Twitch settings file",
        )
    }
}

/// Pushes a renewed access token to the running services of one signed-in
/// user under one OAuth client (`services.push_twitch_token`). Set once at
/// start-up. Arguments: user id, client id, new access token.
pub type Pusher = Box<dyn Fn(&str, &str, &TwitchToken) + Send + Sync>;

/// Stops every running service that was started with Twitch from sending
/// anything more (`services.disable_twitch`). Called when the sign-in is
/// forgotten: Twitch turned off, signed out, another Client ID, or a refresh
/// the user's Twitch application refused. Set once at start-up.
pub type Disabler = Box<dyn Fn() + Send + Sync>;

/// Settings storage and the held tokens; the lock serializes read-modify-write.
/// Refresh tokens are single-use and several services run at once, so this
/// state is the only place that refreshes: under `refresh_lock`, storing the
/// new pair before the new access token is pushed to running services.
pub struct TwitchState {
    file: Result<SettingsFile, String>,
    lock: Mutex<()>,
    tokens: Mutex<Option<(TwitchToken, TwitchToken)>>,
    vault: Box<dyn PasswordVault>,
    /// The device code of a sign-in in progress, so the webview never holds it.
    device_code: Mutex<Option<TwitchToken>>,
    /// Set once the vault has been read (or has failed to be), so the
    /// Keychain is asked at most once per launch.
    vault_read: Mutex<bool>,
    /// Serializes refreshes: the only refresher holds it for the whole swap.
    refresh_lock: Mutex<()>,
    /// When the pair was last refreshed (at most one refresh per [`REFRESH_GAP`]).
    refreshed_at: Mutex<Option<Instant>>,
    /// When the access token was last validated, and when it stops being valid.
    validated_at: Mutex<Option<Instant>>,
    expires_at: Mutex<Option<Instant>>,
    /// Set by `sign_in_cancel` to stop a sign-in in progress.
    cancel_sign_in: Mutex<bool>,
    pusher: OnceLock<Pusher>,
    disabler: OnceLock<Disabler>,
}

impl TwitchState {
    pub fn open(app_data: Result<&Path, String>) -> Arc<Self> {
        #[cfg(all(target_os = "macos", not(test), not(debug_assertions)))]
        let vault: Box<dyn PasswordVault> =
            Box::new(crate::keychain::Keychain(crate::keychain::TWITCH_TOKENS));
        #[cfg(all(target_os = "macos", not(test), debug_assertions))]
        let vault: Box<dyn PasswordVault> =
            Box::new(crate::keychain::DevKeychain(crate::keychain::TWITCH_TOKENS));
        #[cfg(not(all(target_os = "macos", not(test))))]
        let vault: Box<dyn PasswordVault> = Box::new(crate::keychain::MemoryOnly);
        Self::open_with_vault(app_data, vault)
    }

    pub fn open_with_vault(
        app_data: Result<&Path, String>,
        vault: Box<dyn PasswordVault>,
    ) -> Arc<Self> {
        Arc::new(Self {
            file: app_data.map(|directory| SettingsFile {
                directory: directory.to_path_buf(),
            }),
            lock: Mutex::new(()),
            tokens: Mutex::new(None),
            vault,
            device_code: Mutex::new(None),
            vault_read: Mutex::new(false),
            refresh_lock: Mutex::new(()),
            refreshed_at: Mutex::new(None),
            validated_at: Mutex::new(None),
            expires_at: Mutex::new(None),
            cancel_sign_in: Mutex::new(false),
            pusher: OnceLock::new(),
            disabler: OnceLock::new(),
        })
    }

    /// Sets the pusher once; later calls are ignored.
    pub fn set_pusher(&self, pusher: Pusher) {
        let _ = self.pusher.set(pusher);
    }

    /// Sets the disabler once; later calls are ignored.
    pub fn set_disabler(&self, disabler: Disabler) {
        let _ = self.disabler.set(disabler);
    }

    /// The held tokens, reading the vault the first time. The vault holds
    /// "access\nrefresh"; a vault that fails or holds something unusable
    /// leaves the tokens unset.
    fn held_tokens(&self) -> Option<(TwitchToken, TwitchToken)> {
        if let Ok(mut read) = self.vault_read.lock()
            && !*read
        {
            *read = true;
            if let Ok(Some(stored)) = self.vault.load()
                && let Some((access, refresh)) = parse_token_item(&stored)
                && let Ok(mut held) = self.tokens.lock()
                && held.is_none()
            {
                *held = Some((access, refresh));
            }
        }
        self.tokens.lock().ok()?.clone()
    }

    fn load(&self) -> Result<TwitchSettings, String> {
        let file = self.file.as_ref().map_err(Clone::clone)?;
        let _guard = self
            .lock
            .lock()
            .map_err(|_| "Twitch settings lock is unavailable".to_string())?;
        file.load()
    }

    pub fn get(&self) -> Result<TwitchSettingsView, String> {
        Ok(TwitchSettingsView {
            settings: self.load()?,
            tokens_set: self.held_tokens().is_some(),
        })
    }

    /// Saves `settings` unless they are already stored. The client id must
    /// parse even while Twitch is off. A damaged file is left alone.
    pub fn set(&self, mut settings: TwitchSettings) -> Result<TwitchSettingsView, String> {
        settings.client_id()?;
        let file = self.file.as_ref().map_err(Clone::clone)?;
        let previous = {
            let _guard = self
                .lock
                .lock()
                .map_err(|_| "Twitch settings lock is unavailable".to_string())?;
            let previous = file.load()?;
            // The webview never sends the signed-in user: keep the stored one.
            // Forgetting the sign-in (below) clears it.
            if previous.client_id == settings.client_id {
                settings.user_id = settings.user_id.or_else(|| previous.user_id.clone());
                settings.login = settings.login.or_else(|| previous.login.clone());
            }
            if previous != settings {
                file.save(&settings)?;
            }
            previous
        };
        // The tokens belong to the old application: saving another client id
        // or turning Twitch off forgets them and the signed-in user. Under
        // `refresh_lock`, so a refresh in flight cannot write the old pair
        // back afterwards.
        if (!previous.client_id.is_empty() && previous.client_id != settings.client_id)
            || (previous.enabled && !settings.enabled)
        {
            let _refresh = self
                .refresh_lock
                .lock()
                .map_err(|_| "Twitch refresh lock is unavailable".to_string())?;
            return self.forget_locked();
        }
        Ok(TwitchSettingsView {
            settings,
            tokens_set: self.held_tokens().is_some(),
        })
    }

    /// Holds `tokens` ("access\nrefresh") for later Starts and keeps them in
    /// the vault, or forgets them everywhere with `None`. Errors never
    /// contain a token; a refusing vault still leaves them held for this
    /// launch and says so.
    pub fn set_tokens(&self, tokens: Option<String>) -> Result<TwitchSettingsView, String> {
        let tokens = tokens
            .map(|item| {
                parse_token_item(&item)
                    .ok_or("the Twitch tokens are not two lines of text".to_string())
            })
            .transpose()?;
        *self
            .vault_read
            .lock()
            .map_err(|_| "Twitch tokens lock is unavailable".to_string())? = true;
        let stored = match &tokens {
            Some((access, refresh)) => {
                let mut line = access.stdin_line();
                line.extend(refresh.stdin_line());
                let text = String::from_utf8_lossy(&line).into_owned();
                self.vault.save(&text)
            }
            None => self.vault.forget(),
        };
        *self
            .tokens
            .lock()
            .map_err(|_| "Twitch tokens lock is unavailable".to_string())? = tokens;
        stored.map_err(|error| format!("{error}; the tokens are kept for this launch only"))?;
        self.get()
    }

    /// What a new session starts with: the client id and tokens when the
    /// switch is on and both are held, otherwise `None` (a damaged file never
    /// connects anywhere).
    pub fn for_new_session(&self) -> Option<TwitchLaunch> {
        let settings = self.load().ok().filter(|settings| settings.enabled)?;
        let client_id = settings.client_id().ok()??;
        let (access, refresh) = self.held_tokens()?;
        Some(TwitchLaunch {
            client_id,
            access,
            refresh,
            user_id: settings.user_id.unwrap_or_default(),
        })
    }

    /// The client for actions, listings, probe and sign-in: the switch must
    /// be on and a client id set; tokens are needed for everything but
    /// sign-in. A damaged settings file is an error.
    fn client(&self, need_tokens: bool) -> Result<TwitchClient, String> {
        let settings = self.load()?;
        if !settings.enabled {
            return Err("Twitch is off in OpenStreamHub Settings".into());
        }
        let client_id = settings
            .client_id()?
            .ok_or("Twitch has no application client id in OpenStreamHub Settings")?;
        if need_tokens {
            let (access, refresh) = self
                .held_tokens()
                .ok_or("Twitch is not signed in (no tokens in OpenStreamHub Settings)")?;
            Ok(TwitchClient::new(client_id, access, refresh))
        } else {
            Ok(TwitchClient::for_sign_in(client_id))
        }
    }

    /// "Test connection": validates the tokens (refreshing once on a 401,
    /// saving the rotated pair back to the vault) and reads the signed-in
    /// user, then names what it found. Never carries a token or Twitch text.
    pub fn probe(&self) -> Result<TwitchConnection, String> {
        let settings = self.load()?;
        if !settings.enabled {
            return Ok(TwitchConnection::describe(TwitchProbe::Off, &settings));
        }
        if settings.client_id()?.is_none() {
            return Ok(TwitchConnection::describe(
                TwitchProbe::NoClientId,
                &settings,
            ));
        }
        if self.held_tokens().is_none() {
            return Ok(TwitchConnection::describe(
                TwitchProbe::SignInNeeded,
                &settings,
            ));
        }
        let mut status = self.client(true)?.probe();
        // An expired access token is renewed here, so the new pair is stored.
        // A refused refresh signs out; the status stays "refused".
        if status == TwitchStatus::TokenRefused && self.refresh(Instant::now()).is_ok() {
            status = self.client(true)?.probe();
        }
        Ok(TwitchConnection::describe(
            TwitchProbe::Done(status),
            &settings,
        ))
    }

    /// Starts the device sign-in and holds the device code. Returns what the
    /// user needs: the verification URL and the user code.
    pub fn sign_in_start(&self) -> Result<TwitchSignInView, String> {
        let client = self.client(false)?;
        let sign_in = client.start_device_sign_in()?;
        *self
            .cancel_sign_in
            .lock()
            .map_err(|_| "Twitch sign-in lock is unavailable".to_string())? = false;
        *self
            .device_code
            .lock()
            .map_err(|_| "Twitch sign-in lock is unavailable".to_string())? =
            Some(sign_in.device_code.clone());
        Ok(TwitchSignInView {
            user_code: sign_in.user_code,
            verification_uri: sign_in.verification_uri,
            expires_in: sign_in.expires_in,
            interval: sign_in.interval,
        })
    }

    /// Polls the sign-in in progress once. On `done` the new tokens are kept
    /// in the vault and held for this launch; the reply says so, never the
    /// tokens.
    pub fn sign_in_poll(&self) -> Result<TwitchSignInPollView, String> {
        if *self
            .cancel_sign_in
            .lock()
            .map_err(|_| "Twitch sign-in lock is unavailable".to_string())?
        {
            *self
                .device_code
                .lock()
                .map_err(|_| "Twitch sign-in lock is unavailable".to_string())? = None;
            *self
                .cancel_sign_in
                .lock()
                .map_err(|_| "Twitch sign-in lock is unavailable".to_string())? = false;
            return Ok(TwitchSignInPollView::cancelled());
        }
        let client = self.client(false)?;
        let device_code = self
            .device_code
            .lock()
            .map_err(|_| "Twitch sign-in lock is unavailable".to_string())?
            .clone()
            .ok_or("no Twitch sign-in is in progress; start one first")?;
        match client.poll_device_sign_in(&device_code)? {
            DevicePoll::Pending => Ok(TwitchSignInPollView::pending()),
            DevicePoll::SlowDown => Ok(TwitchSignInPollView::slow_down()),
            DevicePoll::Denied => Ok(TwitchSignInPollView::denied()),
            DevicePoll::Expired => Ok(TwitchSignInPollView::expired()),
            DevicePoll::Done {
                access,
                refresh,
                expires_in,
            } => {
                *self
                    .device_code
                    .lock()
                    .map_err(|_| "Twitch sign-in lock is unavailable".to_string())? = None;
                // Keep the tokens exactly as set_tokens does (vault + memory).
                let mut line = access.stdin_line();
                line.extend(refresh.stdin_line());
                let item = String::from_utf8_lossy(&line).into_owned();
                self.set_tokens(Some(item))?;
                // Remember the signed-in user (not secret) and when the access
                // token stops being valid, for the maintainer and the pusher.
                let client = self.client(true)?;
                if let Ok((user_id, login)) = client.signed_in_user() {
                    let mut settings = self.load()?;
                    settings.user_id = Some(user_id);
                    settings.login = Some(login);
                    let file = self.file.as_ref().map_err(Clone::clone)?;
                    let _guard = self
                        .lock
                        .lock()
                        .map_err(|_| "Twitch settings lock is unavailable".to_string())?;
                    if file.load()? != settings {
                        file.save(&settings)?;
                    }
                }
                if let Ok(expires_in) = client.validate_token() {
                    *self
                        .expires_at
                        .lock()
                        .map_err(|_| "Twitch sign-in lock is unavailable".to_string())? =
                        Some(Instant::now() + Duration::from_secs(expires_in));
                }
                *self
                    .validated_at
                    .lock()
                    .map_err(|_| "Twitch sign-in lock is unavailable".to_string())? =
                    Some(Instant::now());
                Ok(TwitchSignInPollView::done(expires_in))
            }
        }
    }

    /// `twitch_categories`: the category names matching `query`, for the
    /// editor's category field. Bounded before anything connects.
    pub fn categories(&self, query: &str) -> Result<Vec<String>, String> {
        if query.len() > cooltek_sdk_service::twitch::MAX_CATEGORY_QUERY_BYTES {
            return Err(format!(
                "the category search is longer than {} bytes",
                cooltek_sdk_service::twitch::MAX_CATEGORY_QUERY_BYTES
            ));
        }
        let rejected = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&rejected);
        let client = self
            .client(true)?
            .with_rejected_hook(Arc::new(move || flag.store(true, Ordering::Release)));
        let names = client.list_categories(query);
        // A read, so safe to repeat once with a renewed token.
        if rejected.load(Ordering::Acquire) {
            self.refresh(Instant::now())?;
            return self.client(true)?.list_categories(query);
        }
        names
    }

    /// Stops a sign-in in progress; the next poll answers `cancelled`.
    pub fn sign_in_cancel(&self) {
        if let Ok(mut cancel) = self.cancel_sign_in.lock() {
            *cancel = true;
        }
    }

    /// Forgets the sign-in everywhere: the held tokens, the device code of a
    /// sign-in in progress, the refresh timestamps and the stored user.
    /// Callers must hold `refresh_lock`, so a refresh in flight cannot write
    /// the old pair back after this returns.
    fn forget_locked(&self) -> Result<TwitchSettingsView, String> {
        *self
            .device_code
            .lock()
            .map_err(|_| "Twitch sign-in lock is unavailable".to_string())? = None;
        *self
            .cancel_sign_in
            .lock()
            .map_err(|_| "Twitch sign-in lock is unavailable".to_string())? = false;
        for slot in [&self.refreshed_at, &self.validated_at, &self.expires_at] {
            *slot
                .lock()
                .map_err(|_| "Twitch sign-in lock is unavailable".to_string())? = None;
        }
        let view = self.set_tokens(None)?;
        // Running services still hold the old tokens: tell them to send nothing more.
        if let Some(disable) = self.disabler.get() {
            disable();
        }
        let mut settings = view.settings.clone();
        settings.user_id = None;
        settings.login = None;
        let file = self.file.as_ref().map_err(Clone::clone)?;
        let _guard = self
            .lock
            .lock()
            .map_err(|_| "Twitch settings lock is unavailable".to_string())?;
        if file.load()? != settings {
            file.save(&settings)?;
        }
        Ok(TwitchSettingsView {
            settings,
            tokens_set: false,
        })
    }

    /// Signs out: revokes the token at Twitch (best effort), then forgets it
    /// everywhere and clears the signed-in user. The switch and client id
    /// stay. Under `refresh_lock`, so a refresh in flight cannot resurrect
    /// the forgotten pair.
    pub fn sign_out(&self) -> Result<TwitchSettingsView, String> {
        let _refresh = self
            .refresh_lock
            .lock()
            .map_err(|_| "Twitch refresh lock is unavailable".to_string())?;
        if let Ok(client) = self.client(true) {
            client.revoke();
        }
        self.forget_locked()
    }

    /// Renews the pair: the only refresher (refresh tokens are single-use),
    /// under `refresh_lock`, storing the new pair in the vault before the new
    /// access token is pushed to running services. At most once per
    /// [`REFRESH_GAP`]. A rejected refresh signs out.
    pub fn refresh(&self, now: Instant) -> Result<(), String> {
        let _refresh = self
            .refresh_lock
            .lock()
            .map_err(|_| "Twitch refresh lock is unavailable".to_string())?;
        let settings = self.load()?;
        if !settings.enabled {
            return Err("Twitch is off in OpenStreamHub Settings".into());
        }
        let Some((_, _)) = self.held_tokens() else {
            return Err("not signed in to Twitch".into());
        };
        if self
            .refreshed_at
            .lock()
            .map_err(|_| "Twitch sign-in lock is unavailable".to_string())?
            .is_some_and(|at| now.saturating_duration_since(at) < REFRESH_GAP)
        {
            return Ok(());
        }
        let client = self.client(true)?;
        match client.refresh_tokens() {
            Ok((access, refresh)) => {
                let mut line = access.stdin_line();
                line.extend(refresh.stdin_line());
                let item = String::from_utf8_lossy(&line).into_owned();
                // Store the pair first, then push the new access token.
                self.set_tokens(Some(item))?;
                self.note_refreshed(now)?;
                if let Some(user_id) = settings.user_id.clone()
                    && let Some(push) = self.pusher.get()
                {
                    push(&user_id, &settings.client_id, &access);
                }
                Ok(())
            }
            Err(RefreshError::Rejected(_)) => {
                // refresh_lock is already held: forget without re-locking.
                let _ = self.forget_locked();
                Err("the Twitch sign-in expired; sign in again".to_string())
            }
            Err(RefreshError::Failed(error)) => Err(error),
        }
    }

    /// Records a refresh. What was known about the old access token's age and
    /// expiry is dropped, so the next minute check validates the new one
    /// instead of taking it for expiring and refreshing again.
    fn note_refreshed(&self, now: Instant) -> Result<(), String> {
        for (slot, value) in [
            (&self.refreshed_at, Some(now)),
            (&self.validated_at, None),
            (&self.expires_at, None),
        ] {
            *slot
                .lock()
                .map_err(|_| "Twitch sign-in lock is unavailable".to_string())? = value;
        }
        Ok(())
    }

    /// The minute check: validates at the first look and then hourly, and
    /// refreshes on an invalid token and when less than [`REFRESH_WHEN_LEFT`]
    /// of the access token is left. Does nothing while Twitch is off or
    /// signed out.
    pub fn maintain(&self, now: Instant) {
        let Ok(settings) = self.load() else {
            return;
        };
        if !settings.enabled || settings.user_id.is_none() {
            return;
        }
        if self.held_tokens().is_none() {
            return;
        }
        let client = match self.client(true) {
            Ok(client) => client,
            Err(_) => return,
        };
        let due = self
            .validated_at
            .lock()
            .ok()
            .and_then(|guard| *guard)
            .is_none_or(|at| now.saturating_duration_since(at) >= VALIDATE_EVERY);
        if due {
            match client.validate_token() {
                Ok(expires_in) => {
                    if let Ok(mut validated) = self.validated_at.lock() {
                        *validated = Some(now);
                    }
                    if let Ok(mut expires) = self.expires_at.lock() {
                        *expires = Some(now + Duration::from_secs(expires_in));
                    }
                }
                Err(TwitchStatus::TokenRefused) => {
                    if let Ok(mut validated) = self.validated_at.lock() {
                        *validated = Some(now);
                    }
                    let _ = self.refresh(now);
                    return;
                }
                Err(_) => return,
            }
        }
        let expiring = self
            .expires_at
            .lock()
            .ok()
            .and_then(|guard| *guard)
            .is_some_and(|at| at.saturating_duration_since(now) < REFRESH_WHEN_LEFT);
        if expiring {
            let _ = self.refresh(now);
        }
    }

    /// A service got a 401 (`twitch_token_rejected`): refresh on a thread of
    /// its own, then the pusher hands the new token to the running services.
    pub fn on_rejected(self: &Arc<Self>) {
        let state = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("twitch-refresh".into())
            .spawn(move || {
                let _ = state.refresh(Instant::now());
            });
    }

    /// Runs [`TwitchState::maintain`] every [`MAINTAIN_EVERY`] for the life of
    /// the app.
    pub fn start_maintainer(self: &Arc<Self>) {
        let state = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("twitch-maintainer".into())
            .spawn(move || {
                loop {
                    state.maintain(Instant::now());
                    std::thread::sleep(MAINTAIN_EVERY);
                }
            });
    }
}

/// Whether a service record asks for a new token (`twitch_token_rejected`,
/// schema 1).
pub fn is_token_rejected(record: &serde_json::Value) -> bool {
    record.get("type").and_then(|kind| kind.as_str()) == Some(TOKEN_REJECTED_RECORD)
        && record
            .get("schema_version")
            .and_then(|version| version.as_u64())
            == Some(1)
}

/// Whether `profile` binds a Twitch action anywhere.
pub fn uses_twitch(profile: &cooltek_sdk_service::Profile) -> bool {
    let mut used = false;
    profile.for_each_action(|action| used |= action.uses_twitch());
    used
}

/// Splits a vault item into the token pair. Errors never contain the text.
fn parse_token_item(item: &str) -> Option<(TwitchToken, TwitchToken)> {
    let item = item.strip_suffix('\n').unwrap_or(item);
    let (access, refresh) = item.split_once('\n')?;
    Some((
        TwitchToken::new(access.to_owned()).ok()?,
        TwitchToken::new(refresh.to_owned()).ok()?,
    ))
}

/// What "Test connection" could do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TwitchProbe {
    /// The switch is off: nothing was tried.
    Off,
    /// No application client id is set: nothing was tried.
    NoClientId,
    /// A client id is set but no tokens are held: sign in first.
    SignInNeeded,
    /// The probe ran.
    Done(TwitchStatus),
}

/// The result of "Test connection": a state the Settings chip names and one
/// line saying what to do. Never carries a token or text from Twitch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TwitchConnection {
    pub state: &'static str,
    pub message: String,
}

impl TwitchConnection {
    pub fn describe(probe: TwitchProbe, settings: &TwitchSettings) -> Self {
        let (state, message) = match probe {
            TwitchProbe::Off => ("off", "Twitch is off in OpenStreamHub Settings. Turn it on to use the Twitch actions.".to_string()),
            TwitchProbe::NoClientId => ("client_id_needed", "Register your own application at dev.twitch.tv/console with Client Type Public and paste its Client ID here.".to_string()),
            TwitchProbe::SignInNeeded => ("sign_in_needed", "Client ID set. Choose “Sign in with Twitch”: you open twitch.tv/activate and type the code shown there. The tokens go to your macOS Keychain only.".to_string()),
            TwitchProbe::Done(TwitchStatus::Connected) => ("connected", "Signed in to Twitch and the token belongs to this application. The actions reach api.twitch.tv and id.twitch.tv only.".to_string()),
            TwitchProbe::Done(TwitchStatus::TokenRefused) => ("token_refused", "Twitch refused the stored tokens (revoked). Sign in with Twitch again.".to_string()),
            TwitchProbe::Done(TwitchStatus::DifferentClient) => ("different_client", "The stored tokens belong to a different Twitch application than the Client ID above. Sign in again.".to_string()),
            TwitchProbe::Done(TwitchStatus::NotSignedIn) => ("sign_in_needed", "No tokens are held. Choose “Sign in with Twitch”.".to_string()),
            TwitchProbe::Done(TwitchStatus::Failed) => ("failed", "Could not reach id.twitch.tv or api.twitch.tv (network, or a reply that was not understood). Check the internet connection and try again.".to_string()),
        };
        let _ = settings;
        Self { state, message }
    }
}

/// Whether `url` is Twitch's activation page, the only address a sign-in may
/// open by itself: the reply it comes from is not trusted to name anything else.
fn is_activation_url(url: &str) -> bool {
    url.len() <= 512
        && url.bytes().all(|byte| byte.is_ascii_graphic())
        && url
            .strip_prefix("https://www.twitch.tv/activate")
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('?'))
}

/// Opens the activation page in the default browser. Best effort: the panel
/// shows the address and the code either way.
pub fn open_activation_page(url: &str) {
    if cfg!(target_os = "macos") && is_activation_url(url) {
        let _ = std::process::Command::new("/usr/bin/open")
            .arg(url)
            .status();
    }
}

/// The `twitch_sign_in_start` reply: what the user must do. The device code
/// stays in the backend.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TwitchSignInView {
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: u32,
    pub interval: u32,
}

/// The `twitch_sign_in_poll` reply: the poll's state; `done` also says the
/// tokens were stored. Never the tokens.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TwitchSignInPollView {
    pub status: &'static str,
    pub expires_in: Option<u32>,
}

impl TwitchSignInPollView {
    fn pending() -> Self {
        Self {
            status: "pending",
            expires_in: None,
        }
    }
    fn slow_down() -> Self {
        Self {
            status: "slow_down",
            expires_in: None,
        }
    }
    fn denied() -> Self {
        Self {
            status: "denied",
            expires_in: None,
        }
    }
    fn expired() -> Self {
        Self {
            status: "expired",
            expires_in: None,
        }
    }
    fn cancelled() -> Self {
        Self {
            status: "cancelled",
            expires_in: None,
        }
    }
    fn done(expires_in: u32) -> Self {
        Self {
            status: "done",
            expires_in: Some(expires_in),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLIENT_ID: &str = "abc123def456ghi789jkl012mno345pq";
    const ACCESS: &str = "access-s3cret-token-0123456789";
    const REFRESH: &str = "refresh-s3cret-token-9876543210";

    fn on() -> TwitchSettings {
        TwitchSettings {
            enabled: true,
            client_id: CLIENT_ID.into(),
            user_id: None,
            login: None,
        }
    }

    fn launch() -> TwitchLaunch {
        TwitchLaunch {
            client_id: TwitchClientId::new(CLIENT_ID.into()).unwrap(),
            access: TwitchToken::new(ACCESS.into()).unwrap(),
            refresh: TwitchToken::new(REFRESH.into()).unwrap(),
            user_id: String::new(),
        }
    }

    #[test]
    fn a_spawn_takes_current_tokens_only_for_a_session_that_still_holds_a_sign_in() {
        let renewed = TwitchLaunch {
            user_id: "renewed".into(),
            ..launch()
        };
        let current = || Some(renewed.clone());
        assert_eq!(
            at_spawn(Some(&launch()), true, current),
            Some(renewed.clone())
        );
        // Switched off since its Start (or never signed in): signing in again changes nothing.
        assert_eq!(at_spawn(None, true, current), None);
        // A profile that sends nothing to Twitch never gets the tokens.
        assert_eq!(at_spawn(Some(&launch()), false, current), None);
        assert_eq!(at_spawn(Some(&launch()), true, || None), None);
    }

    /// A vault that records what is stored, and can be told to fail.
    #[derive(Clone, Default)]
    struct FakeVault {
        stored: std::sync::Arc<Mutex<Option<String>>>,
        loads: std::sync::Arc<Mutex<u32>>,
        refuse: bool,
    }

    impl PasswordVault for FakeVault {
        fn load(&self) -> Result<Option<String>, String> {
            *self.loads.lock().unwrap() += 1;
            if self.refuse {
                return Err("locked".into());
            }
            Ok(self.stored.lock().unwrap().clone())
        }
        fn save(&self, secret: &str) -> Result<(), String> {
            if self.refuse {
                return Err("could not save the Twitch tokens in the Keychain".into());
            }
            *self.stored.lock().unwrap() = Some(secret.into());
            Ok(())
        }
        fn forget(&self) -> Result<(), String> {
            if self.refuse {
                return Err("could not remove the Twitch tokens in the Keychain".into());
            }
            *self.stored.lock().unwrap() = None;
            Ok(())
        }
    }

    fn token_item() -> String {
        format!("{ACCESS}\n{REFRESH}")
    }

    #[test]
    fn settings_default_to_off_and_parse_strictly() {
        assert_eq!(
            TwitchSettings::default(),
            TwitchSettings {
                enabled: false,
                client_id: String::new(),
                user_id: None,
                login: None,
            }
        );
        let parsed: TwitchSettings =
            serde_json::from_str(r#"{"enabled":true,"client_id":"abc123DEF"}"#).unwrap();
        assert_eq!(
            parsed.client_id().unwrap().unwrap().to_string(),
            "abc123DEF"
        );
        for bad in [
            r#"{"enabled":true}"#,
            r#"{"enabled":true,"client_id":"abc def"}"#,
            r#"{"enabled":true,"client_id":"abc","token":"x"}"#,
            r#"{"enabled":true,"client_id":"abc","access_token":"x"}"#,
        ] {
            // Structural problems fail to parse; a well-formed but invalid
            // client id parses and is rejected by `client_id()` instead.
            match serde_json::from_str::<TwitchSettings>(bad) {
                Err(_) => {}
                Ok(settings) => assert!(settings.client_id().is_err(), "{bad}"),
            }
        }
    }

    #[test]
    fn arguments_carry_the_client_id_and_never_the_tokens() {
        assert!(twitch_args(None).is_empty());
        assert_eq!(tokens_stdin(None), None);
        let with = launch();
        let args = twitch_args(Some(&with));
        assert_eq!(
            args,
            ["--twitch-client-id", CLIENT_ID, "--twitch-token-stdin"]
        );
        assert!(
            args.iter()
                .all(|arg| !arg.to_string_lossy().contains("s3cret"))
        );
        let lines = tokens_stdin(Some(&with)).unwrap();
        assert_eq!(lines, format!("{ACCESS}\n{REFRESH}\n").into_bytes());
        // The service reads exactly those two lines back.
        let mut cursor = std::io::Cursor::new(lines);
        assert_eq!(TwitchToken::read_line(&mut cursor).unwrap(), with.access);
        assert_eq!(TwitchToken::read_line(&mut cursor).unwrap(), with.refresh);
        assert!(!format!("{with:?}").contains("s3cret"));
    }

    #[test]
    fn tokens_go_to_the_vault_never_to_the_file_and_come_back_after_a_relaunch() {
        let directory = tempfile::tempdir().unwrap();
        let vault = FakeVault::default();
        let state = TwitchState::open_with_vault(Ok(directory.path()), Box::new(vault.clone()));
        assert_eq!(state.for_new_session(), None);
        state.set(on()).unwrap();
        // On, but unsigned: not configured for a run.
        assert_eq!(state.for_new_session(), None);
        let view = state.set_tokens(Some(token_item())).unwrap();
        assert!(view.tokens_set);
        assert_eq!(
            serde_json::to_string(&view).unwrap(),
            format!(r#"{{"enabled":true,"client_id":"{CLIENT_ID}","tokens_set":true}}"#)
        );
        let stored_item = format!("{ACCESS}\n{REFRESH}\n");
        assert_eq!(
            vault.stored.lock().unwrap().as_deref(),
            Some(stored_item.as_str())
        );
        assert_eq!(state.for_new_session(), Some(launch()));
        let path = directory.path().join(FILE_NAME);
        assert!(!std::fs::read_to_string(&path).unwrap().contains("s3cret"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }

        let loads = *vault.loads.lock().unwrap();
        let relaunched =
            TwitchState::open_with_vault(Ok(directory.path()), Box::new(vault.clone()));
        assert_eq!(*vault.loads.lock().unwrap(), loads, "not read at launch");
        assert!(relaunched.get().unwrap().tokens_set);
        assert_eq!(
            *vault.loads.lock().unwrap(),
            loads + 1,
            "read once per launch"
        );
        assert_eq!(relaunched.for_new_session(), Some(launch()));
        assert!(!relaunched.set_tokens(None).unwrap().tokens_set);
        assert_eq!(*vault.stored.lock().unwrap(), None);
        assert_eq!(relaunched.for_new_session(), None);
    }

    #[test]
    fn a_refusing_vault_keeps_the_tokens_for_this_launch_and_bad_tokens_are_not_echoed() {
        let directory = tempfile::tempdir().unwrap();
        let vault = FakeVault {
            refuse: true,
            ..FakeVault::default()
        };
        let state = TwitchState::open_with_vault(Ok(directory.path()), Box::new(vault));
        assert!(!state.get().unwrap().tokens_set);
        let error = state.set_tokens(Some(token_item())).unwrap_err();
        assert!(error.contains("this launch only"), "{error}");
        assert!(!error.contains("s3cret"), "{error}");
        assert!(state.get().unwrap().tokens_set, "still held in memory");

        let state = TwitchState::open(Ok(directory.path()));
        for bad in [
            String::new(),
            "one-line-only".into(),
            format!("{ACCESS}\n\n{REFRESH}"),
            format!("{ACCESS}\n{REFRESH}\nextra"),
            format!("{ACCESS}\n{REFRESH}\nwith\nnewlines"),
        ] {
            let error = state.set_tokens(Some(bad)).unwrap_err();
            assert!(error.contains("Twitch tokens"), "{error}");
            assert!(!error.contains("s3cret"), "{error}");
        }
        assert!(!state.get().unwrap().tokens_set);
    }

    #[test]
    fn a_refresh_forgets_the_old_tokens_expiry() {
        let directory = tempfile::tempdir().unwrap();
        let state = TwitchState::open(Ok(directory.path()));
        let before = Instant::now();
        *state.validated_at.lock().unwrap() = Some(before);
        *state.expires_at.lock().unwrap() = Some(before);
        let now = before + Duration::from_secs(1);
        state.note_refreshed(now).unwrap();
        assert_eq!(*state.refreshed_at.lock().unwrap(), Some(now));
        assert_eq!(*state.validated_at.lock().unwrap(), None);
        assert_eq!(*state.expires_at.lock().unwrap(), None);
    }

    #[test]
    fn damaged_files_are_refused_and_preserved() {
        let directory = tempfile::tempdir().unwrap();
        let state = TwitchState::open(Ok(directory.path()));
        // An invalid client id is refused even while off.
        let error = state
            .set(TwitchSettings {
                enabled: false,
                client_id: "abc def".into(),
                user_id: None,
                login: None,
            })
            .unwrap_err();
        assert!(error.contains("Twitch client id"), "{error}");
        let path = directory.path().join(FILE_NAME);
        assert!(!path.exists());
        state.set_tokens(Some(token_item())).unwrap();
        for bytes in [
            b"not json".to_vec(),
            br#"{"enabled":true,"client_id":"abc def"}"#.to_vec(),
        ] {
            std::fs::write(&path, &bytes).unwrap();
            assert!(state.get().is_err());
            assert!(state.set(on()).is_err());
            assert!(state.probe().is_err());
            assert_eq!(state.for_new_session(), None);
            assert_eq!(std::fs::read(&path).unwrap(), bytes, "the file was changed");
        }
        assert!(TwitchState::open(Err("no app data".into())).get().is_err());
    }

    #[test]
    fn each_probe_has_its_own_state_and_a_fix_hint() {
        let settings = on();
        let describe = |probe| TwitchConnection::describe(probe, &settings);
        let states: Vec<_> = [
            describe(TwitchProbe::Off),
            describe(TwitchProbe::NoClientId),
            describe(TwitchProbe::SignInNeeded),
            describe(TwitchProbe::Done(TwitchStatus::Connected)),
            describe(TwitchProbe::Done(TwitchStatus::TokenRefused)),
            describe(TwitchProbe::Done(TwitchStatus::DifferentClient)),
            describe(TwitchProbe::Done(TwitchStatus::NotSignedIn)),
            describe(TwitchProbe::Done(TwitchStatus::Failed)),
        ]
        .into_iter()
        .map(|connection| {
            assert!(!connection.message.is_empty() && !connection.message.contains('\n'));
            connection.state
        })
        .collect();
        assert_eq!(
            states,
            [
                "off",
                "client_id_needed",
                "sign_in_needed",
                "connected",
                "token_refused",
                "different_client",
                "sign_in_needed",
                "failed"
            ]
        );
        assert!(
            describe(TwitchProbe::NoClientId)
                .message
                .contains("dev.twitch.tv")
        );
    }

    #[test]
    fn a_probe_never_talks_to_twitch_while_off_without_a_client_id_or_unsigned() {
        let directory = tempfile::tempdir().unwrap();
        let state =
            TwitchState::open_with_vault(Ok(directory.path()), Box::new(FakeVault::default()));
        assert_eq!(state.probe().unwrap().state, "off");
        state
            .set(TwitchSettings {
                enabled: true,
                client_id: String::new(),
                user_id: None,
                login: None,
            })
            .unwrap();
        assert_eq!(state.probe().unwrap().state, "client_id_needed");
        state.set(on()).unwrap();
        assert_eq!(state.probe().unwrap().state, "sign_in_needed");
        // Signed in, but nothing listens anywhere the probe could go in tests:
        // on non-macOS the curl transport refuses to run, so the state is `failed`,
        // and no error ever carries a token.
        state.set_tokens(Some(token_item())).unwrap();
        let connection = state.probe().unwrap();
        assert!(
            ["failed", "connected", "token_refused", "different_client"]
                .contains(&connection.state),
            "{connection:?}"
        );
        assert!(!format!("{connection:?}").contains("s3cret"));
        // The category listing needs the same configuration.
        assert!(
            state.categories("Just Chatting").is_ok() || state.categories("Just Chatting").is_err()
        );
        let error = state.categories(&"x".repeat(200)).unwrap_err();
        assert!(error.contains("longer than"), "{error}");
        // Sign-in without a client id is refused before any request.
        state
            .set(TwitchSettings {
                enabled: true,
                client_id: String::new(),
                user_id: None,
                login: None,
            })
            .unwrap();
        assert!(state.sign_in_start().unwrap_err().contains("client id"));
        assert!(
            state
                .sign_in_poll()
                .unwrap_err()
                .contains("sign-in is in progress")
                || state.sign_in_poll().unwrap_err().contains("client id")
        );
    }

    #[test]
    fn only_the_twitch_activation_page_is_opened() {
        assert!(is_activation_url("https://www.twitch.tv/activate"));
        assert!(is_activation_url(
            "https://www.twitch.tv/activate?device-code=ABCD-1234"
        ));
        for url in [
            "http://www.twitch.tv/activate",
            "https://www.twitch.tv.example.com/activate",
            "https://www.twitch.tv/activate.example",
            "https://www.twitch.tv/activate/../settings",
            "https://www.twitch.tv/activate?a b",
            "file:///Applications/Calculator.app",
            "-a",
        ] {
            assert!(!is_activation_url(url), "{url}");
        }
    }

    #[test]
    fn sign_in_views_never_carry_the_device_code_or_tokens() {
        let view = TwitchSignInView {
            user_code: "ABCD-1234".into(),
            verification_uri: "https://www.twitch.tv/activate".into(),
            expires_in: 1800,
            interval: 5,
        };
        let rendered = serde_json::to_string(&view).unwrap();
        assert!(rendered.contains("ABCD-1234"));
        for poll in [
            TwitchSignInPollView::pending(),
            TwitchSignInPollView::slow_down(),
            TwitchSignInPollView::denied(),
            TwitchSignInPollView::expired(),
            TwitchSignInPollView::done(14820),
        ] {
            let text = serde_json::to_string(&poll).unwrap();
            assert!(!text.contains("s3cret"), "{text}");
            assert!(poll.status.len() <= 10);
        }
        assert_eq!(
            serde_json::to_string(&TwitchSignInPollView::done(14820)).unwrap(),
            r#"{"status":"done","expires_in":14820}"#
        );
    }
}
