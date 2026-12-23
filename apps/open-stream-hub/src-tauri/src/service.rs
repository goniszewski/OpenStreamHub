//! Supervises `masterhub-service run` child processes, the only path that may
//! execute profile actions. The app never runs actions in-process: it writes a
//! private profile snapshot, spawns the service for one exact interface, relays
//! its JSONL stdout as `service://record` events without interpreting them, and
//! reports the process lifecycle as `service://status`.
//!
//! A stop is one of two kinds ([`StopKind`]), each followed by a wait of up to
//! `STOP_GRACE` and then a SIGKILL of the child's process group. A software-mode
//! run is started with `--blank-on-stop`: an automatic stop (a restart) sends one
//! SIGINT (a second Ctrl-C would make the service exit immediately, so it is
//! never repeated), and the service blanks the keypad's keys or the dial's screen
//! and keeps the module in software mode for the next run. A user's stop (Stop,
//! Module control leaving App, Quit through `Services::stop_all`) closes the
//! child's stdin instead, and the service restores hardware mode, so the
//! built-in animation comes back, and the next run takes software mode again.
//! (A module that was sent a feature read while in hardware mode ignores
//! software mode until it is replugged or re-enumerated, `session.rs`.) The
//! child runs in its own process group so a terminal Ctrl-C aimed at the app
//! (e.g. during `tauri dev`) does not reach it a second time.
//!
//! The binary is bundled as a Tauri sidecar (`bundle.externalBin`), which the
//! bundler installs next to the app executable without the target-triple
//! suffix. It is found next to the app executable or, in debug builds only,
//! via `OPEN_STREAM_HUB_SERVICE` or in a workspace `target/` directory.

use crate::{feed, replay};
use cooltek_sdk_cli::{capture::encode_hex, device::parse_path};
use cooltek_sdk_service::{Action, Profile};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeSet, HashMap},
    ffi::{OsStr, OsString},
    fs,
    io::{self, BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, ExitStatus, Stdio},
    sync::{
        Arc, Mutex, MutexGuard, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub const RECORD_EVENT: &str = "service://record";
pub const STATUS_EVENT: &str = "service://status";
/// Overrides the service binary location (debug builds only).
pub const BINARY_ENV: &str = "OPEN_STREAM_HUB_SERVICE";

/// Longest stdout line relayed as a record; matches the service's own limit.
pub const MAX_LINE_BYTES: usize = 65_536;
/// Characters kept from a line that is relayed as a `raw` record.
pub const RAW_LINE_CHARS: usize = 512;
/// Bytes of stderr kept for the `exited` status.
pub const STDERR_TAIL_BYTES: usize = 4096;
/// How long a stop waits after SIGINT before killing the process group.
pub const STOP_GRACE: Duration = Duration::from_secs(3);
/// How long the supervisor waits for the pipes to drain after the child is
/// reaped; a grandchild holding a pipe open cannot delay `exited` beyond it.
const DRAIN_GRACE: Duration = Duration::from_millis(500);
const POLL: Duration = Duration::from_millis(20);
const PROFILE_DIR: &str = "service-profiles";
pub const SHUTTING_DOWN: &str = "the app is shutting down";

fn binary_name() -> &'static str {
    if cfg!(windows) {
        "masterhub-service.exe"
    } else {
        "masterhub-service"
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartRequest {
    pub profile: Profile,
    pub path_hex: String,
    pub execute: bool,
    pub software_mode: bool,
    /// The saved profile `profile` was started from, when the editor holds
    /// it unchanged; null for an unsaved draft. Only used to find the current
    /// position for a profile key (next/previous).
    #[serde(default)]
    pub profile_id: Option<String>,
    /// The saved profile the editor's draft was opened from, sent even when
    /// the draft was edited since (then `profile_id` is null). Only used to
    /// refuse an Execute run derived from a dry-run-only imported profile.
    #[serde(default)]
    pub source_profile_id: Option<String>,
    /// The module control settings a managed session started with, set
    /// by the session driver only. Never deserialized: a request naming it is
    /// refused as an unknown field.
    #[serde(skip)]
    pub display: Option<crate::display::DisplayLaunch>,
    /// The OBS endpoint and in-memory password a managed session started
    /// with, set by the session driver only. Never deserialized, so a profile
    /// or a frontend request can never choose where OBS actions connect.
    #[serde(skip)]
    pub obs: Option<crate::obs::ObsLaunch>,
    /// The Streamlabs endpoint and token a managed session started with, set
    /// like `obs` by the session driver only and never deserialized.
    #[serde(skip)]
    pub streamlabs: Option<crate::streamlabs::StreamlabsLaunch>,
    /// The Twitch client id and tokens a managed session started with, set
    /// like `obs` by the session driver only and never deserialized.
    #[serde(skip)]
    pub twitch: Option<crate::twitch::TwitchLaunch>,
}

/// True when `profile` binds a `profile` action anywhere: flat bindings,
/// keypad action tiles on any page, or dial function bindings. Only then is
/// `--profile-switch-requests` passed, so a profile without the feature
/// runs with exactly the arguments it had before (an older sidecar keeps
/// working).
pub fn uses_profile_action(profile: &Profile) -> bool {
    let is_profile = |action: &Action| matches!(action, Action::Profile { .. });
    profile
        .bindings
        .iter()
        .any(|binding| is_profile(&binding.action))
        || profile.keypad.iter().any(|keypad| {
            keypad
                .pages
                .iter()
                .flat_map(|page| page.slots.iter().flatten())
                .any(|tile| match tile {
                    cooltek_sdk_service::KeypadTile::Action { bindings, .. } => {
                        bindings.iter().any(|binding| is_profile(&binding.action))
                    }
                    _ => false,
                })
        })
        || profile.dial_functions.iter().flatten().any(|function| {
            function
                .bindings
                .iter()
                .any(|binding| is_profile(&binding.action))
        })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceState {
    Starting,
    Running,
    Stopping,
    Exited,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct StatusPayload {
    pub service_id: String,
    pub state: ServiceState,
    pub execute: bool,
    /// Only on `exited`: the exit code, or null when ended by a signal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<Option<i32>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stderr_tail: Option<String>,
}

impl StatusPayload {
    pub fn new(service_id: &str, state: ServiceState, execute: bool) -> Self {
        Self {
            service_id: service_id.into(),
            state,
            execute,
            exit_code: None,
            error: None,
            stderr_tail: None,
        }
    }

    pub fn failed(service_id: &str, execute: bool, error: String) -> Self {
        Self {
            error: Some(error),
            ..Self::new(service_id, ServiceState::Failed, execute)
        }
    }

    pub fn exited(service_id: &str, execute: bool, code: Option<i32>, stderr: String) -> Self {
        Self {
            exit_code: Some(code),
            stderr_tail: Some(stderr),
            ..Self::new(service_id, ServiceState::Exited, execute)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RecordPayload {
    pub service_id: String,
    pub record: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ServiceMessage {
    Record(RecordPayload),
    Status(StatusPayload),
}

pub type Emit = Arc<dyn Fn(ServiceMessage) + Send + Sync>;

/// Returns the stable id `service:<lowercase path hex>` for a valid path.
pub fn service_id(path_hex: &str) -> Result<String, String> {
    Ok(format!("service:{}", encode_hex(&parse_path(path_hex)?)))
}

/// Action execution exists only on macOS; refuse it elsewhere before spawning.
pub fn check_execute_supported(execute: bool) -> Result<(), String> {
    if execute && !cfg!(target_os = "macos") {
        return Err("executing actions is supported only on macOS".into());
    }
    Ok(())
}

/// Arguments for `masterhub-service`; passed directly, never through a shell.
/// `--exit-on-stdin-eof` is always passed: [`Services::start_with_stdin`] keeps
/// the child's stdin pipe open for the child's whole life, so the service stops
/// cleanly (restoring hardware mode) when this app dies, even by SIGKILL, or
/// when the user stops it or quits ([`StopKind::HandBack`] closes the pipe). A
/// software-mode run also gets `--blank-on-stop`: the app's own restarts
/// ([`StopKind::Blank`], SIGINT) blank the module's screens and keep it in
/// software mode, so the restarted run can enter software mode again.
/// `profile_switch_requests` is set for session-managed runs: the service then
/// reports `profile` key actions as `profile_switch_requested` records, which
/// the session driver resolves against the saved profiles.
pub fn service_args(
    profile: &Path,
    path_hex: &str,
    execute: bool,
    software_mode: bool,
    profile_switch_requests: bool,
) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec![
        "run".into(),
        "--profile".into(),
        profile.into(),
        "--path-hex".into(),
        path_hex.into(),
        "--exit-on-stdin-eof".into(),
        // Lighting and the module's own LED report reach the module through the run that holds it.
        "--control".into(),
    ];
    if execute {
        args.push("--execute".into());
    }
    if software_mode {
        args.push("--software-mode".into());
        args.push("--blank-on-stop".into());
    }
    if profile_switch_requests {
        args.push("--profile-switch-requests".into());
    }
    args
}

fn is_workspace_root(directory: &Path) -> bool {
    fs::read_to_string(directory.join("Cargo.toml")).is_ok_and(|manifest| {
        manifest.lines().any(|line| {
            let line = line.trim();
            line == "[workspace]" || line.starts_with("[workspace.")
        })
    })
}

/// Finds the service binary: (with `dev_fallback`) `env_override` when it
/// names a file, then next to the app executable, then (with `dev_fallback`)
/// `target/debug` and `target/release` of every ancestor workspace root of
/// `exe_dir`. Release builds never honor the override, so an environment
/// variable cannot redirect a shipped app to another binary.
pub fn resolve_service_binary(
    env_override: Option<&OsStr>,
    exe_dir: Option<&Path>,
    dev_fallback: bool,
) -> Result<PathBuf, String> {
    let mut checked = Vec::new();
    let mut candidates = Vec::new();
    if let Some(path) = env_override.filter(|value| dev_fallback && !value.is_empty()) {
        candidates.push(PathBuf::from(path));
    }
    if let Some(exe_dir) = exe_dir {
        candidates.push(exe_dir.join(binary_name()));
        if dev_fallback {
            for root in exe_dir.ancestors().filter(|dir| is_workspace_root(dir)) {
                for profile in ["debug", "release"] {
                    candidates.push(root.join("target").join(profile).join(binary_name()));
                }
            }
        }
    }
    for candidate in candidates {
        if candidate.is_file() {
            return Ok(candidate);
        }
        checked.push(candidate.display().to_string());
    }
    let checked = if checked.is_empty() {
        "no locations".to_string()
    } else {
        checked.join(", ")
    };
    let hint = if dev_fallback {
        format!(
            "Build it with `cargo build -p cooltek-sdk-cli --bin masterhub-service` or set \
             {BINARY_ENV} to its path."
        )
    } else {
        "Reinstall the app; the service is bundled next to it.".to_string()
    };
    Err(format!(
        "could not find {name}. Checked: {checked}. {hint}",
        name = binary_name()
    ))
}

/// A private profile snapshot handed to one child; removed when dropped.
#[derive(Debug)]
pub struct TempProfile {
    path: PathBuf,
}

impl TempProfile {
    /// Writes `profile` to a new, uniquely named file (0600) in `directory`
    /// (created 0700).
    pub fn write(directory: &Path, profile: &Profile) -> Result<Self, String> {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
            builder.mode(0o700);
            builder
                .create(directory)
                .map_err(|error| format!("could not create the service folder: {error}"))?;
            fs::set_permissions(directory, fs::Permissions::from_mode(0o700))
                .map_err(|error| format!("could not secure the service folder: {error}"))?;
        }
        #[cfg(not(unix))]
        builder
            .create(directory)
            .map_err(|error| format!("could not create the service folder: {error}"))?;

        let bytes = serde_json::to_vec(profile)
            .map_err(|error| format!("could not encode profile: {error}"))?;
        let path = directory.join(format!("profile-{}.json", uuid::Uuid::new_v4()));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options
            .open(&path)
            .map_err(|error| format!("could not write the service profile: {error}"))?;
        // Owns the path from here, so a failed write still removes the file.
        let snapshot = Self { path };
        io::Write::write_all(&mut file, &bytes)
            .and_then(|()| file.sync_all())
            .map_err(|error| format!("could not write the service profile: {error}"))?;
        Ok(snapshot)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempProfile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Where profile snapshots live under the app data folder.
pub fn profile_dir(app_data: &Path) -> PathBuf {
    app_data.join(PROFILE_DIR)
}

/// Removes snapshots left behind by a crashed previous run.
pub fn clean_stale_profiles(directory: &Path) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("profile-") && name.ends_with(".json") {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Reads one line of at most `max` bytes, newline excluded. Returns `None` at
/// EOF, otherwise whether the line was longer than `max`; an over-long line
/// is consumed through its newline and only its first `max` bytes are kept.
pub fn read_line_bounded(
    reader: &mut impl BufRead,
    max: usize,
    line: &mut Vec<u8>,
) -> io::Result<Option<bool>> {
    line.clear();
    let (mut any, mut overflow) = (false, false);
    loop {
        let available = match reader.fill_buf() {
            Ok(available) => available,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        if available.is_empty() {
            return Ok(any.then_some(overflow));
        }
        any = true;
        let newline = available.iter().position(|&byte| byte == b'\n');
        let chunk = &available[..newline.unwrap_or(available.len())];
        let room = max.saturating_sub(line.len());
        overflow |= chunk.len() > room;
        line.extend_from_slice(&chunk[..chunk.len().min(room)]);
        let used = newline.map_or(available.len(), |index| index + 1);
        reader.consume(used);
        if newline.is_some() {
            return Ok(Some(overflow));
        }
    }
}

/// Maps one stdout line to a record: parsed JSON as-is, or `{type: raw}` with
/// at most `RAW_LINE_CHARS` characters for over-long or non-JSON lines. Blank
/// lines produce nothing.
pub fn record_payload(service_id: &str, line: &[u8], truncated: bool) -> Option<RecordPayload> {
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    if !truncated && line.iter().all(u8::is_ascii_whitespace) {
        return None;
    }
    let record = (!truncated)
        .then(|| serde_json::from_slice::<Value>(line).ok())
        .flatten()
        .unwrap_or_else(|| {
            let text: String = String::from_utf8_lossy(line)
                .chars()
                .take(RAW_LINE_CHARS)
                .collect();
            serde_json::json!({ "type": "raw", "line": text })
        });
    Some(RecordPayload {
        service_id: service_id.into(),
        record,
    })
}

fn lock_child(child: &Mutex<Child>) -> MutexGuard<'_, Child> {
    child
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// True while the child has not been reaped, so its pid cannot be reused.
fn unreaped(child: &mut Child) -> bool {
    matches!(child.try_wait(), Ok(None))
}

/// Sends SIGINT to the child only; the service cancels its own subprocesses.
fn interrupt(child: &mut Child) {
    #[cfg(unix)]
    if let Ok(pid) = libc::pid_t::try_from(child.id()) {
        // SAFETY: plain syscall; the caller holds the child lock and checked it
        // is unreaped, so `pid` still names this child.
        unsafe { libc::kill(pid, libc::SIGINT) };
    }
    #[cfg(not(unix))]
    let _ = child.kill();
}

/// SIGKILLs the child's whole process group (it is the group leader), so
/// in-flight system tools do not outlive it. A `run_program` child leads a
/// group of its own and is out of reach here: one running at this moment
/// keeps running (the service kills them itself on its other exits).
fn force_kill(child: &mut Child) {
    #[cfg(unix)]
    if let Ok(pid) = libc::pid_t::try_from(child.id()) {
        // SAFETY: as in `interrupt`; the group id equals the unreaped leader's pid.
        unsafe { libc::kill(-pid, libc::SIGKILL) };
    }
    let _ = child.kill();
}

/// SIGKILLs what is left of the process group led by the reaped child `pid`,
/// so grandchildren (e.g. in-flight system tools) do not outlive the service.
/// The group has no leader any more, so ESRCH (no members) is expected.
fn kill_group(pid: u32) {
    #[cfg(unix)]
    if let Ok(pid) = libc::pid_t::try_from(pid) {
        // SAFETY: plain syscall on the child's own process group.
        unsafe { libc::killpg(pid, libc::SIGKILL) };
    }
    #[cfg(not(unix))]
    let _ = pid;
}

/// Tells the plugin host which plugins a run uses while it executes its actions; `None` once it does not.
pub type PluginUsage = Arc<dyn Fn(&str, Option<BTreeSet<String>>) + Send + Sync>;
/// Carries one `plugin_invoke` or `plugin_check` record of the run `service_id` to its plugin; the reply goes back to
/// the run.
pub type PluginInvoke = Arc<dyn Fn(&str, &Value, crate::plugin_host::Reply) + Send + Sync>;
/// Carries one `plugin_event` record of the run `service_id` to its plugin; nothing comes back.
pub type PluginEvent = Arc<dyn Fn(&str, &Value) + Send + Sync>;
/// Carries one `plugin_key` record of the run `service_id` (a key shown or hidden) to its plugin, with the run's
/// number ([`next_run`]) and the way to send the run that plugin's images; nothing comes back.
pub type PluginKey = Arc<dyn Fn(&str, u64, &Value, crate::plugin_host::RunControl) + Send + Sync>;
/// Says the run `service_id` with that number ended (its process is gone), so its keys are forgotten.
pub type PluginRunEnded = Arc<dyn Fn(&str, u64) + Send + Sync>;

/// A number for a new run, growing with each, so a late record of an ended run is told from one of a later run that
/// reuses its service id.
fn next_run() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::SeqCst)
}

/// How module runs reach the plugin host (`plugin_host.rs`), set once the host is up.
#[derive(Clone)]
pub struct PluginHooks {
    pub usage: PluginUsage,
    pub invoke: PluginInvoke,
    pub event: PluginEvent,
    pub key: PluginKey,
    pub ended: PluginRunEnded,
}

impl PluginHooks {
    pub fn for_host(host: &crate::plugin_host::PluginHost) -> Self {
        let (usage, invoke, event) = (host.clone(), host.clone(), host.clone());
        let (key, ended) = (host.clone(), host.clone());
        Self {
            usage: Arc::new(move |service_id, plugins| usage.set_usage(service_id, plugins)),
            invoke: Arc::new(move |service_id, record, reply| {
                invoke.invoke(service_id, record, reply)
            }),
            event: Arc::new(move |service_id, record| event.event(service_id, record)),
            key: Arc::new(move |service_id, run, record, control| {
                key.key(service_id, run, record, control)
            }),
            ended: Arc::new(move |service_id, run| ended.run_ended(service_id, run)),
        }
    }
}

/// The plugins a run uses and whether it was started able to run them.
#[derive(Default)]
struct RunPlugins {
    used: BTreeSet<String>,
    host: bool,
    /// Set by the supervisor, under this lock, when it reports the run's end; no usage is reported after it.
    ended: bool,
}

struct ServiceHandle {
    plugins: Arc<Mutex<RunPlugins>>,
    child: Arc<Mutex<Child>>,
    /// Whether the run executes its actions now; a mode switch changes it in place.
    execute: Arc<AtomicBool>,
    stopping: Arc<AtomicBool>,
    /// Set after `exited` is emitted, so the id can be reused.
    done: Arc<AtomicBool>,
    profile_path: Option<PathBuf>,
    emit: Emit,
    join: Option<JoinHandle<()>>,
    control: Arc<ControlPipe>,
    /// The Twitch user and OAuth client this run was started with, so a
    /// renewed token reaches only runs of that user under that client id.
    twitch_user: Option<String>,
    twitch_client_id: Option<String>,
    /// Whether this run was started with an OBS or a Streamlabs connection, so
    /// switching either off in Settings can stop it (`obs_disable`, `streamlabs_disable`).
    obs: bool,
    streamlabs: bool,
}

/// This app's end of a running service's control channel: its stdin pipe, which stays open until the child is
/// reaped (so the pipe closes early only when this process dies, or on Quit), and the requests waiting for an answer.
pub struct ControlPipe {
    stdin: Mutex<Option<ChildStdin>>,
    waiters: Mutex<HashMap<u64, mpsc::Sender<Value>>>,
    next: AtomicU64,
    /// Set by the first failed or timed-out write: the pipe may now end in a partial line, so no request is written
    /// after it. The pipe itself stays open until the child is reaped.
    broken: AtomicBool,
    /// Stops the child with SIGINT once the channel broke (see `Services::start_with_stdin`).
    on_broken: OnceLock<Box<dyn Fn() + Send + Sync>>,
}

/// The largest profile handed to a running service in place, leaving room for
/// the envelope within the service's 64 KiB line bound. Writes have a deadline
/// regardless of the platform's pipe capacity; larger profiles restart the run.
pub const IN_PLACE_PROFILE_MAX: usize = 48 * 1024;

/// How long a control request waits for the service's answer.
pub const CONTROL_TIMEOUT: Duration = Duration::from_secs(3);

impl ControlPipe {
    fn new(stdin: Option<ChildStdin>) -> Self {
        Self {
            stdin: Mutex::new(stdin),
            waiters: Mutex::new(HashMap::new()),
            next: AtomicU64::new(1),
            broken: AtomicBool::new(false),
            on_broken: OnceLock::new(),
        }
    }

    /// Closes the pipe: the child sees end of file, and later requests are refused.
    fn close(&self) {
        *self
            .stdin
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    }

    /// Hands a `control_result` record to the request that is waiting for it.
    fn deliver(&self, record: Value) {
        let Some(id) = record.get("id").and_then(Value::as_u64) else {
            return;
        };
        let waiter = self
            .waiters
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&id);
        if let Some(waiter) = waiter {
            let _ = waiter.send(record);
        }
    }

    /// Sends one request (a JSON object with a `type`) and waits for its answer. An `ok: false` answer is an error
    /// carrying the service's own message.
    pub fn request(&self, mut body: Value, timeout: Duration) -> Result<Value, String> {
        let deadline = Instant::now() + timeout;
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        body["id"] = id.into();
        let (sender, receiver) = mpsc::channel();
        self.waiters
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(id, sender);
        let forget = || {
            self.waiters
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&id);
        };
        let written = (|| {
            let mut stdin = loop {
                if Instant::now() >= deadline {
                    return Err("the running module did not answer in time".to_string());
                }
                match self.stdin.try_lock() {
                    Ok(stdin) => break stdin,
                    Err(std::sync::TryLockError::Poisoned(error)) => break error.into_inner(),
                    Err(std::sync::TryLockError::WouldBlock) => {
                        thread::sleep(Duration::from_millis(1))
                    }
                }
            };
            if self.broken.load(Ordering::SeqCst) {
                return Err(
                    "the control channel to this run failed; the run is stopping".to_string(),
                );
            }
            #[cfg(unix)]
            let result = match stdin.as_mut() {
                Some(pipe) => write_control_line(pipe, format!("{body}\n").as_bytes(), deadline),
                None => return Err("the run on this module has ended".to_string()),
            };
            // Live runs are Unix-only; here a timed-out writer keeps the pipe and drops it when its write returns.
            #[cfg(not(unix))]
            let result =
                write_control_threaded(&mut stdin, format!("{body}\n").into_bytes(), deadline);
            // A partial line must never be followed by another request. The pipe is not closed here: a closed
            // stdin is the Quit stop, which hands the module back to hardware mode, and the session manager's
            // restart would then find it ignoring software mode. The child is stopped with SIGINT instead
            // (below), which blanks its screens and keeps software mode, and the pipe closes once it is reaped.
            let broke = result.is_err() && !self.broken.swap(true, Ordering::SeqCst);
            Ok((result, broke))
        })();
        let written = match written {
            Ok((result, broke)) => {
                if broke && let Some(stop) = self.on_broken.get() {
                    stop();
                }
                result
            }
            Err(error) => Err(error),
        };
        if let Err(error) = written {
            forget();
            return Err(error);
        }
        match receiver.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(record) if record.get("ok").and_then(Value::as_bool) == Some(true) => Ok(record),
            Ok(record) => Err(record
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("the running module refused the request")
                .to_string()),
            Err(_) => {
                forget();
                Err("the running module did not answer in time".to_string())
            }
        }
    }
}

#[cfg(unix)]
fn write_control_line(
    pipe: &mut ChildStdin,
    mut bytes: &[u8],
    deadline: Instant,
) -> Result<(), String> {
    use std::os::fd::AsRawFd;
    let fd = pipe.as_raw_fd();
    // SAFETY: only changes flags on the live pipe owned under the stdin lock.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(format!(
            "could not make the control pipe non-blocking: {}",
            io::Error::last_os_error()
        ));
    }
    while !bytes.is_empty() {
        if Instant::now() >= deadline {
            return Err("the running module did not answer in time".into());
        }
        match io::Write::write(pipe, bytes) {
            Ok(0) => return Err("the control pipe closed during the request".into()),
            Ok(written) => bytes = &bytes[written..],
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(1))
            }
            Err(error) => return Err(format!("could not reach the running module: {error}")),
        }
    }
    Ok(())
}

#[cfg(any(not(unix), test))]
fn write_control_threaded(
    stdin: &mut Option<ChildStdin>,
    bytes: Vec<u8>,
    deadline: Instant,
) -> Result<(), String> {
    // Anonymous pipes have no portable non-blocking mode. Give ownership to
    // one writer instead of letting a blocked OS write pin the caller. On a
    // timeout the channel stays unusable; the supervisor can stop the child,
    // and the detached writer drops the pipe when that write returns.
    let mut pipe = stdin.take().ok_or("the run on this module has ended")?;
    let (sender, receiver) = mpsc::channel();
    thread::Builder::new()
        .name("control-pipe-write".into())
        .spawn(move || {
            let result = io::Write::write_all(&mut pipe, &bytes)
                .map_err(|error| format!("could not reach the running module: {error}"));
            let _ = sender.send((pipe, result));
        })
        .map_err(|error| format!("could not start the control writer: {error}"))?;
    match receiver.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok((pipe, Ok(()))) => {
            *stdin = Some(pipe);
            Ok(())
        }
        Ok((_, Err(error))) => Err(error),
        Err(_) => Err("the running module did not answer in time".into()),
    }
}

impl ServiceHandle {
    fn finished(&self) -> bool {
        self.done.load(Ordering::SeqCst) || self.join.as_ref().is_some_and(JoinHandle::is_finished)
    }

    /// Emits `stopping` once and sends SIGINT, unless the child already exited.
    fn request_stop(&self, service_id: &str) {
        stop_once(
            &self.child,
            &self.stopping,
            &self.execute,
            &self.emit,
            service_id,
        );
    }

    /// Emits `stopping` once and closes the child's stdin, the user's stop and the app-exit stop: the service then
    /// restores hardware mode (footer reason `stdin_closed`) instead of blanking its screens as it does after SIGINT.
    fn request_quit(&self, service_id: &str) {
        {
            let mut child = lock_child(&self.child);
            if unreaped(&mut child) && !self.stopping.swap(true, Ordering::SeqCst) {
                (self.emit)(ServiceMessage::Status(StatusPayload::new(
                    service_id,
                    ServiceState::Stopping,
                    self.execute.load(Ordering::SeqCst),
                )));
            }
        }
        self.control.close();
    }

    fn kill_if_running(&self) {
        let mut child = lock_child(&self.child);
        if unreaped(&mut child) {
            force_kill(&mut child);
        }
    }
}

/// Emits `stopping` once and sends SIGINT, unless the child already exited or a stop was already requested (a
/// second SIGINT would make the service exit at once, without its cleanup).
fn stop_once(
    child: &Mutex<Child>,
    stopping: &AtomicBool,
    execute: &AtomicBool,
    emit: &Emit,
    service_id: &str,
) {
    let mut child = lock_child(child);
    if unreaped(&mut child) && !stopping.swap(true, Ordering::SeqCst) {
        emit(ServiceMessage::Status(StatusPayload::new(
            service_id,
            ServiceState::Stopping,
            execute.load(Ordering::SeqCst),
        )));
        interrupt(&mut child);
    }
}

fn wait_until(deadline: Instant, mut ready: impl FnMut() -> bool) -> bool {
    loop {
        if ready() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(POLL);
    }
}

/// How a run is stopped. Both wait up to the grace period, then SIGKILL.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StopKind {
    /// SIGINT, for the stops the app makes itself to restart a run: a software-mode run blanks its screens and stays
    /// in software mode (`--blank-on-stop`), so the restarted run takes software mode at once.
    Blank,
    /// Closes the run's stdin, for the user's stops: the service restores hardware mode (footer `stdin_closed`), so
    /// the built-in animation returns.
    HandBack,
}

/// Running service children by id.
#[derive(Default)]
pub struct Services {
    services: Mutex<HashMap<String, ServiceHandle>>,
    /// Set by `stop_all` (app exit) under the lock; no child starts after it.
    closed: AtomicBool,
    /// Held across a service start (stop the path's feed, spawn, register)
    /// and across a live feed start (check, register), so a feed can never
    /// open a path between a service's feed stop and its registration
    /// (`start_service`, `start_feed_checked`). Taken before any other lock.
    claims: Mutex<()>,
    /// The plugin host's hooks, when it runs.
    plugins: OnceLock<PluginHooks>,
}

impl Services {
    /// Connects module runs to the plugin host; runs started before keep running without it.
    pub fn set_plugin_hooks(&self, hooks: PluginHooks) {
        let _ = self.plugins.set(hooks);
    }

    /// Records the plugins a just-started run uses, and whether it was started with `--plugin-host`, and tells the
    /// host while the run executes.
    fn attach_plugins(&self, service_id: &str, used: BTreeSet<String>, host: bool) {
        let (run, execute) = {
            let services = self.lock();
            let Some(handle) = services.get(service_id) else {
                return;
            };
            (Arc::clone(&handle.plugins), Arc::clone(&handle.execute))
        };
        self.update_usage(service_id, &run, &execute, |run| {
            run.used = used;
            run.host = host;
        });
    }

    /// Changes a run's plugin record and tells the host what the run needs now, all under the record's lock: the
    /// supervisor reports a run's end under the same lock, so a report for a run that just exited can never land
    /// after that final one and keep its plugins running.
    fn update_usage(
        &self,
        service_id: &str,
        run: &Mutex<RunPlugins>,
        execute: &AtomicBool,
        change: impl FnOnce(&mut RunPlugins),
    ) {
        let mut run = run.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        change(&mut run);
        if !run.ended
            && let Some(hooks) = self.plugins.get()
        {
            let used = execute.load(Ordering::SeqCst).then(|| run.used.clone());
            (hooks.usage)(service_id, used);
        }
    }

    fn claim(&self) -> MutexGuard<'_, ()> {
        self.claims
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, ServiceHandle>> {
        self.services
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// True once app exit began; every later start is refused.
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    pub fn is_running(&self, service_id: &str) -> bool {
        self.lock()
            .get(service_id)
            .is_some_and(|handle| !handle.finished())
    }

    /// The control channel of a running service, if one runs under this id.
    pub fn control(&self, service_id: &str) -> Option<Arc<ControlPipe>> {
        self.lock()
            .get(service_id)
            .filter(|handle| !handle.finished())
            .map(|handle| Arc::clone(&handle.control))
    }

    /// Switches a running service between executing its actions and only logging them, in place: nothing restarts.
    /// The run's recorded mode follows, and a fresh `running` status carries it to the frontend. An error leaves the
    /// mode as it was, and the caller falls back to restarting the run.
    pub fn set_mode(&self, service_id: &str, execute: bool) -> Result<(), String> {
        let (pipe, flag, emit, plugins) = {
            let services = self.lock();
            let handle = services
                .get(service_id)
                .filter(|handle| !handle.finished())
                .ok_or_else(|| format!("service {service_id} is not running"))?;
            (
                Arc::clone(&handle.control),
                Arc::clone(&handle.execute),
                Arc::clone(&handle.emit),
                Arc::clone(&handle.plugins),
            )
        };
        pipe.request(
            serde_json::json!({"type":"mode","execute":execute}),
            CONTROL_TIMEOUT,
        )?;
        flag.store(execute, Ordering::SeqCst);
        // Plugins run only for executing runs: Live starts them, Test stops them.
        self.update_usage(service_id, &plugins, &flag, |_| {});
        emit(ServiceMessage::Status(StatusPayload::new(
            service_id,
            ServiceState::Running,
            execute,
        )));
        Ok(())
    }

    /// Hands a running service a new profile, in place: nothing restarts, and the next input is planned with it. Only
    /// for a profile small enough to cross the pipe without ever blocking this thread; the service refuses a run that
    /// draws on its module. An error leaves the run as it was, and the caller falls back to restarting it.
    pub fn set_profile(&self, service_id: &str, profile: &Profile) -> Result<(), String> {
        let value = serde_json::to_value(profile).map_err(|error| error.to_string())?;
        if value.to_string().len() > IN_PLACE_PROFILE_MAX {
            return Err("the profile is too large to hand over in place".into());
        }
        let (pipe, plugins, execute, twitch) = {
            let services = self.lock();
            let handle = services
                .get(service_id)
                .filter(|handle| !handle.finished())
                .ok_or_else(|| format!("service {service_id} is not running"))?;
            (
                Arc::clone(&handle.control),
                Arc::clone(&handle.plugins),
                Arc::clone(&handle.execute),
                handle.twitch_user.is_some(),
            )
        };
        // A run started without a Twitch sign-in reports Twitch messages as unavailable; it takes such a profile by
        // restarting, which reads the current sign-in.
        if !twitch && crate::twitch::uses_twitch(profile) {
            return Err(
                "the profile now sends Twitch messages, which this run was not started for".into(),
            );
        }
        let used = crate::plugins::plugins_used(profile);
        // A run started without the plugin host cannot run plugin actions; it takes such a profile by restarting.
        if !used.is_empty()
            && !plugins
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .host
        {
            return Err("the profile now uses plugins, which this run was not started for".into());
        }
        pipe.request(
            serde_json::json!({"type":"profile","profile":value}),
            CONTROL_TIMEOUT,
        )?;
        self.update_usage(service_id, &plugins, &execute, |run| run.used = used);
        Ok(())
    }

    /// Hands a renewed Twitch access token to every running service started
    /// signed in as `user_id` under the OAuth client `client_id`, over its
    /// control channel (`twitch_token`). A run
    /// that does not take it keeps its old token, and its next press fails with
    /// the sign-in error. The token is never logged or emitted.
    pub fn push_twitch_token(
        &self,
        user_id: &str,
        client_id: &str,
        token: &cooltek_sdk_service::twitch::TwitchToken,
    ) -> usize {
        let pipes: Vec<Arc<ControlPipe>> = self
            .lock()
            .values()
            .filter(|handle| {
                !handle.finished()
                    && handle.twitch_user.as_deref() == Some(user_id)
                    && handle.twitch_client_id.as_deref() == Some(client_id)
            })
            .map(|handle| Arc::clone(&handle.control))
            .collect();
        pipes
            .iter()
            .filter(|pipe| {
                pipe.request(
                    cooltek_sdk_service::twitch::token_push_request(token),
                    CONTROL_TIMEOUT,
                )
                .is_ok()
            })
            .count()
    }

    /// Tells every running service that was started with Twitch to send
    /// nothing more (`twitch_disable`), because Twitch was turned off or
    /// signed out. The count is the services that acknowledged it.
    pub fn disable_twitch(&self) -> usize {
        let pipes: Vec<Arc<ControlPipe>> = self
            .lock()
            .values()
            .filter(|handle| !handle.finished() && handle.twitch_user.is_some())
            .map(|handle| Arc::clone(&handle.control))
            .collect();
        pipes
            .iter()
            .filter(|pipe| {
                pipe.request(
                    cooltek_sdk_service::twitch::disable_request(),
                    CONTROL_TIMEOUT,
                )
                .is_ok()
            })
            .count()
    }

    /// Tells every running service started with OBS to connect to it no more
    /// (`obs_disable`), because OBS was switched off in Settings.
    pub fn disable_obs(&self) -> usize {
        self.disable_where(
            |handle| handle.obs,
            cooltek_sdk_service::obs::disable_request(),
        )
    }

    /// Like [`Services::disable_obs`], for Streamlabs (`streamlabs_disable`).
    pub fn disable_streamlabs(&self) -> usize {
        self.disable_where(
            |handle| handle.streamlabs,
            cooltek_sdk_service::streamlabs::disable_request(),
        )
    }

    fn disable_where(
        &self,
        started_with: impl Fn(&ServiceHandle) -> bool,
        request: serde_json::Value,
    ) -> usize {
        let pipes: Vec<Arc<ControlPipe>> = self
            .lock()
            .values()
            .filter(|handle| !handle.finished() && started_with(handle))
            .map(|handle| Arc::clone(&handle.control))
            .collect();
        pipes
            .iter()
            .filter(|pipe| pipe.request(request.clone(), CONTROL_TIMEOUT).is_ok())
            .count()
    }

    /// Ids of services whose child has not exited, sorted.
    pub fn running_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .lock()
            .iter()
            .filter(|(_, handle)| !handle.finished())
            .map(|(id, _)| id.clone())
            .collect();
        ids.sort();
        ids
    }

    /// Spawns `program args` as `service_id`, emitting `starting`, then
    /// `running` or `failed`. A duplicate running id is rejected without any
    /// event. `profile` is removed once the child is reaped. Refused without
    /// any event once `stop_all` began.
    #[cfg(test)]
    pub fn start(
        &self,
        service_id: String,
        execute: bool,
        program: &Path,
        args: Vec<OsString>,
        profile: Option<TempProfile>,
        emit: Emit,
    ) -> Result<String, String> {
        self.start_with_stdin(service_id, execute, program, args, profile, None, emit)
    }

    /// [`Services::start`] that writes `stdin` (the secret lines) to the
    /// child's stdin pipe right after spawning. The child's stdin is always a
    /// pipe, with or without `stdin`, and this process keeps its end open
    /// until the child is reaped: it closes only when the child exits or this
    /// app dies, which a service started with `--exit-on-stdin-eof` treats as
    /// a stop. The bytes are far below the pipe buffer, so the write never
    /// blocks. They never appear
    /// in the arguments, the environment or any emitted message. They are not
    /// wiped from memory: other plaintext copies of the password stay in this
    /// process (the in-memory setting and each session's snapshot) and in the
    /// child for their whole lives, so a core dump would contain it.
    #[allow(clippy::too_many_arguments)]
    pub fn start_with_stdin(
        &self,
        service_id: String,
        execute: bool,
        program: &Path,
        args: Vec<OsString>,
        profile: Option<TempProfile>,
        mut stdin: Option<Vec<u8>>,
        emit: Emit,
    ) -> Result<String, String> {
        let mut services = self.lock();
        if self.is_closed() {
            return Err(SHUTTING_DOWN.into());
        }
        if let Some(handle) = services.get(&service_id) {
            if !handle.finished() {
                return Err(format!("service {service_id} is already running"));
            }
            if let Some(join) = services
                .remove(&service_id)
                .and_then(|mut old| old.join.take())
            {
                let _ = join.join();
            }
        }
        let status =
            |state| ServiceMessage::Status(StatusPayload::new(&service_id, state, execute));
        emit(status(ServiceState::Starting));
        let mut command = Command::new(program);
        command
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                let error = format!("could not start {}: {error}", program.display());
                emit(ServiceMessage::Status(StatusPayload::failed(
                    &service_id,
                    execute,
                    error.clone(),
                )));
                return Err(error);
            }
        };
        // Never dropped here: the supervisor holds it until the child is reaped.
        let mut stdin_pipe = child.stdin.take();
        if let (Some(bytes), Some(pipe)) = (stdin.as_mut(), stdin_pipe.as_mut()) {
            // A child that exits at once fails its own password read; its
            // exit is reported like any other.
            let _ = io::Write::write_all(pipe, bytes);
            // Best effort only: the compiler may drop this store, and other
            // plaintext copies of the password remain in memory regardless.
            bytes.fill(0);
        }
        drop(stdin);
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let child = Arc::new(Mutex::new(child));
        let done = Arc::new(AtomicBool::new(false));
        emit(status(ServiceState::Running));

        let profile_path = profile.as_ref().map(|profile| profile.path().to_path_buf());
        let control = Arc::new(ControlPipe::new(stdin_pipe));
        let execute_now = Arc::new(AtomicBool::new(execute));
        let stopping = Arc::new(AtomicBool::new(false));
        // A broken control channel stops the run like Stop (SIGINT), never by closing stdin (the Quit stop).
        {
            let (child, stopping, execute, emit, id) = (
                Arc::clone(&child),
                Arc::clone(&stopping),
                Arc::clone(&execute_now),
                Arc::clone(&emit),
                service_id.clone(),
            );
            let _ = control.on_broken.set(Box::new(move || {
                stop_once(&child, &stopping, &execute, &emit, &id)
            }));
        }
        let run_plugins: Arc<Mutex<RunPlugins>> = Arc::default();
        let supervisor = Supervisor {
            plugins: self.plugins.get().cloned(),
            run_plugins: Arc::clone(&run_plugins),
            service_id: service_id.clone(),
            run: next_run(),
            execute: Arc::clone(&execute_now),
            child: Arc::clone(&child),
            done: Arc::clone(&done),
            emit: Arc::clone(&emit),
            control: Arc::clone(&control),
        };
        let join = thread::Builder::new()
            .name(format!("supervise {service_id}"))
            .spawn(move || supervisor.run(stdout, stderr, profile));
        let join = match join {
            Ok(join) => join,
            Err(error) => {
                let mut child = lock_child(&child);
                force_kill(&mut child);
                let _ = child.wait();
                if let Some(path) = &profile_path {
                    let _ = fs::remove_file(path);
                }
                let error = format!("could not supervise the service: {error}");
                emit(ServiceMessage::Status(StatusPayload::failed(
                    &service_id,
                    execute,
                    error.clone(),
                )));
                return Err(error);
            }
        };
        services.insert(
            service_id.clone(),
            ServiceHandle {
                plugins: run_plugins,
                child,
                execute: execute_now,
                stopping,
                done,
                profile_path,
                emit,
                join: Some(join),
                control,
                twitch_user: None,
                twitch_client_id: None,
                obs: false,
                streamlabs: false,
            },
        );
        Ok(service_id)
    }

    /// SIGINT ([`StopKind::Blank`]), up to `grace` for a clean exit, then SIGKILL. Returns once the child is reaped
    /// and `exited` emitted. Unknown ids are ignored.
    pub fn stop(&self, service_id: &str, grace: Duration) -> Result<(), String> {
        self.stop_as(service_id, grace, StopKind::Blank)
    }

    /// [`Services::stop`] of either kind: SIGINT, or closing the child's stdin.
    pub fn stop_as(&self, service_id: &str, grace: Duration, kind: StopKind) -> Result<(), String> {
        let (join, done) = {
            let mut services = self.lock();
            let Some(handle) = services.get_mut(service_id) else {
                return Ok(());
            };
            match kind {
                StopKind::Blank => handle.request_stop(service_id),
                StopKind::HandBack => handle.request_quit(service_id),
            }
            (handle.join.take(), Arc::clone(&handle.done))
        };
        let reaped = wait_until(Instant::now() + grace, || done.load(Ordering::SeqCst));
        if !reaped && let Some(handle) = self.lock().get(service_id) {
            handle.kill_if_running();
        }
        match join {
            Some(join) => {
                let _ = join.join();
            }
            // Another stop owns the join; wait for it to finish the child.
            None => {
                wait_until(Instant::now() + grace + Duration::from_secs(2), || {
                    done.load(Ordering::SeqCst)
                });
            }
        }
        let mut services = self.lock();
        if services
            .get(service_id)
            .is_some_and(|handle| handle.done.load(Ordering::SeqCst))
        {
            services.remove(service_id);
        }
        Ok(())
    }

    /// Stops several services in parallel, each its own way: every stop goes out at once, so the whole call is
    /// bounded by one `stop`, not by their sum.
    pub fn stop_many(&self, stops: &[(String, StopKind)], grace: Duration) {
        thread::scope(|scope| {
            for (service_id, kind) in stops {
                scope.spawn(move || {
                    if let Err(error) = self.stop_as(service_id, grace, *kind) {
                        eprintln!("could not stop {service_id}: {error}");
                    }
                });
            }
        });
    }

    /// App exit: close every child's stdin (so a software-mode run restores
    /// hardware mode rather than blanking, see [`service_args`]), wait up to
    /// `grace`, SIGKILL the rest, and wait briefly for reaping without joining
    /// threads, so a stuck pipe never blocks exit. Profile snapshots are
    /// removed either way. Later starts are refused.
    pub fn stop_all(&self, grace: Duration) {
        let services = self.lock();
        self.closed.store(true, Ordering::SeqCst);
        for (service_id, handle) in services.iter() {
            handle.request_quit(service_id);
        }
        let all_done = || services.values().all(ServiceHandle::finished);
        if !wait_until(Instant::now() + grace, all_done) {
            for handle in services.values() {
                handle.kill_if_running();
            }
            wait_until(Instant::now() + Duration::from_millis(500), all_done);
        }
        for path in services
            .values()
            .filter_map(|handle| handle.profile_path.as_ref())
        {
            let _ = fs::remove_file(path);
        }
    }
}

struct Supervisor {
    /// The plugin host's hooks: `plugin_invoke` records go to it, and the run's end is reported.
    plugins: Option<PluginHooks>,
    /// The run's plugin record, shared with its handle; its end is reported under this lock.
    run_plugins: Arc<Mutex<RunPlugins>>,
    service_id: String,
    /// This run's number ([`next_run`]).
    run: u64,
    execute: Arc<AtomicBool>,
    child: Arc<Mutex<Child>>,
    done: Arc<AtomicBool>,
    emit: Emit,
    /// The child's stdin pipe and pending control requests; the pipe is kept
    /// open until the child is reaped, so it closes early only when this
    /// process dies.
    control: Arc<ControlPipe>,
}

impl Supervisor {
    fn run(
        self,
        stdout: Option<impl Read + Send + 'static>,
        stderr: Option<impl Read + Send + 'static>,
        profile: Option<TempProfile>,
    ) {
        // Set once `exited` is about to be emitted; late lines are dropped.
        let closed = Arc::new(AtomicBool::new(false));
        let tail = Arc::new(Mutex::new(Vec::new()));
        let (drained_tx, drained_rx) = mpsc::channel::<()>();
        let mut readers = 0;
        if let Some(stdout) = stdout {
            let run = self.run;
            let (id, emit, closed, drained, control, plugins) = (
                self.service_id.clone(),
                Arc::clone(&self.emit),
                Arc::clone(&closed),
                drained_tx.clone(),
                Arc::clone(&self.control),
                self.plugins.clone(),
            );
            let spawned = thread::Builder::new()
                .name(format!("stdout {}", self.service_id))
                .spawn(move || {
                    relay_records(
                        &id,
                        run,
                        stdout,
                        &closed,
                        &control,
                        plugins.as_ref(),
                        &*emit,
                    );
                    let _ = drained.send(());
                });
            readers += usize::from(spawned.is_ok());
        }
        if let Some(stderr) = stderr {
            let (tail, drained) = (Arc::clone(&tail), drained_tx.clone());
            let spawned = thread::Builder::new()
                .name(format!("stderr {}", self.service_id))
                .spawn(move || {
                    keep_tail(stderr, &tail);
                    let _ = drained.send(());
                });
            readers += usize::from(spawned.is_ok());
        }
        drop(drained_tx);

        let pid = lock_child(&self.child).id();
        let status = self.reap();
        {
            let mut run = self
                .run_plugins
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            run.ended = true;
            if let Some(plugins) = &self.plugins {
                (plugins.usage)(&self.service_id, None);
            }
        }
        self.control.close();
        kill_group(pid);
        let deadline = Instant::now() + DRAIN_GRACE;
        for _ in 0..readers {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if drained_rx.recv_timeout(remaining).is_err() {
                break;
            }
        }
        closed.store(true, Ordering::SeqCst);
        // After the records are drained, so no late `plugin_key` brings a key of this run back.
        if let Some(plugins) = &self.plugins {
            (plugins.ended)(&self.service_id, self.run);
        }
        drop(profile);
        let stderr_tail =
            String::from_utf8_lossy(&tail.lock().unwrap_or_else(|poisoned| poisoned.into_inner()))
                .into_owned();
        (self.emit)(ServiceMessage::Status(StatusPayload::exited(
            &self.service_id,
            self.execute.load(Ordering::SeqCst),
            status.and_then(|status| status.code()),
            stderr_tail,
        )));
        self.done.store(true, Ordering::SeqCst);
    }

    /// Polls rather than blocking in `wait`, so stop can signal under the lock
    /// while the pid is known to be unreaped.
    fn reap(&self) -> Option<ExitStatus> {
        loop {
            {
                let mut child = lock_child(&self.child);
                match child.try_wait() {
                    Ok(Some(status)) => return Some(status),
                    Ok(None) => {}
                    Err(_) => {
                        force_kill(&mut child);
                        return child.wait().ok();
                    }
                }
            }
            thread::sleep(POLL);
        }
    }
}

fn relay_records(
    service_id: &str,
    run: u64,
    stdout: impl Read,
    closed: &AtomicBool,
    control: &Arc<ControlPipe>,
    plugins: Option<&PluginHooks>,
    emit: &(dyn Fn(ServiceMessage) + Send + Sync),
) {
    let mut reader = BufReader::new(stdout);
    let mut line = Vec::new();
    while let Ok(Some(truncated)) = read_line_bounded(&mut reader, MAX_LINE_BYTES, &mut line) {
        if closed.load(Ordering::SeqCst) {
            return;
        }
        if let Some(record) = record_payload(service_id, &line, truncated) {
            // Answers to control requests go to whoever asked, not to the record log.
            if record.record.get("type").and_then(Value::as_str) == Some("control_result") {
                control.deliver(record.record);
                continue;
            }
            // Input a plugin hears: not a log record, and nothing comes back.
            if record.record.get("type").and_then(Value::as_str) == Some("plugin_event") {
                if let Some(plugins) = plugins {
                    (plugins.event)(service_id, &record.record);
                }
                continue;
            }
            // A key of a plugin action shown or hidden: not a log record, and nothing comes back. The plugin's images
            // for it go back on the run's control channel.
            if record.record.get("type").and_then(Value::as_str) == Some("plugin_key") {
                if let Some(plugins) = plugins {
                    let control = Arc::clone(control);
                    (plugins.key)(
                        service_id,
                        run,
                        &record.record,
                        Arc::new(move |body| control.request(body, CONTROL_TIMEOUT).map(drop)),
                    );
                }
                continue;
            }
            // A press asking a plugin to act or to answer a check: the host answers on the run's control channel.
            // Not a log record.
            if matches!(
                record.record.get("type").and_then(Value::as_str),
                Some("plugin_invoke" | "plugin_check")
            ) {
                if let (Some(plugins), Some(request)) = (
                    plugins,
                    record.record.get("request").and_then(Value::as_u64),
                ) {
                    let control = Arc::clone(control);
                    (plugins.invoke)(
                        service_id,
                        &record.record,
                        Box::new(move |result| {
                            let _ =
                                control.request(plugin_result(request, result), CONTROL_TIMEOUT);
                        }),
                    );
                }
                continue;
            }
            emit(ServiceMessage::Record(record));
        }
    }
}

/// The control request that answers the run's `plugin_invoke` or `plugin_check` record `request`: `value` only for a
/// check's answer, `error` only for a failure.
fn plugin_result(request: u64, result: crate::plugin_host::Answer) -> Value {
    let mut message =
        serde_json::json!({"type":"plugin_result","request":request,"ok":result.is_ok()});
    match result {
        Ok(None) => {}
        Ok(Some(value)) => message["value"] = Value::Bool(value),
        Err(error) => message["error"] = Value::String(error),
    }
    message
}

fn keep_tail(mut stderr: impl Read, tail: &Mutex<Vec<u8>>) {
    let mut buffer = [0; 4096];
    loop {
        match stderr.read(&mut buffer) {
            Ok(0) => return,
            Ok(read) => {
                let mut tail = tail.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                tail.extend_from_slice(&buffer[..read]);
                let excess = tail.len().saturating_sub(STDERR_TAIL_BYTES);
                tail.drain(..excess);
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

/// The request checks `start_service` runs before spawning: a valid profile
/// and an execute mode this platform supports. The session driver runs the
/// same checks for a start while asleep, which spawns nothing yet.
pub fn check_request(request: &StartRequest) -> Result<(), String> {
    replay::validate_profile(&request.profile)?;
    for id in [&request.profile_id, &request.source_profile_id]
        .into_iter()
        .flatten()
    {
        crate::store::validate_id(id)?;
    }
    check_execute_supported(request.execute)
}

/// The `start_service` command without Tauri: validates, stops a read-only
/// feed on the same interface, writes the snapshot, and spawns `program`.
/// `display_args` (from `display::display_args`, empty unless a managed
/// session started with module control `App` on a keypad or dial) are
/// appended unchanged, then the
/// session's OBS, Streamlabs and Twitch arguments (`obs::obs_args`,
/// `streamlabs::streamlabs_args`, `twitch::twitch_args`); its secrets go to the
/// child's stdin only ([`secret_stdin`]).
/// Failures after the id is known (except a duplicate) emit `failed`.
#[allow(clippy::too_many_arguments)]
pub fn start_service(
    services: &Services,
    request: StartRequest,
    profile_switch_requests: bool,
    display_args: Vec<OsString>,
    app_data: Result<&Path, String>,
    program: Result<PathBuf, String>,
    stop_feed: impl FnOnce(&str) -> Result<(), String>,
    emit: Emit,
) -> Result<String, String> {
    let service_id = service_id(&request.path_hex)?;
    // Until the process is registered, no live feed can start on its path.
    let _claim = services.claim();
    if services.is_closed() {
        return Err(SHUTTING_DOWN.into());
    }
    if services.is_running(&service_id) {
        return Err(format!("service {service_id} is already running"));
    }
    let path_hex = encode_hex(&parse_path(&request.path_hex)?);
    let prepared = (|| {
        check_request(&request)?;
        let program = program?;
        let directory = profile_dir(app_data?);
        stop_feed(&feed::feed_id(&feed::FeedSource::Live {
            path_hex: path_hex.clone(),
        })?)?;
        let profile = TempProfile::write(&directory, &request.profile)?;
        Ok::<_, String>((program, profile))
    })();
    let (program, profile) = prepared.inspect_err(|error| {
        emit(ServiceMessage::Status(StatusPayload::failed(
            &service_id,
            request.execute,
            error.clone(),
        )))
    })?;
    let mut args = service_args(
        profile.path(),
        &path_hex,
        request.execute,
        request.software_mode,
        profile_switch_requests,
    );
    let used = crate::plugins::plugins_used(&request.profile);
    let plugin_host = !used.is_empty() && services.plugins.get().is_some();
    if plugin_host {
        args.push("--plugin-host".into());
    }
    args.extend(display_args);
    args.extend(crate::obs::obs_args(request.obs.as_ref()));
    args.extend(crate::streamlabs::streamlabs_args(
        request.streamlabs.as_ref(),
    ));
    args.extend(crate::twitch::twitch_args(request.twitch.as_ref()));
    let started = services.start_with_stdin(
        service_id,
        request.execute,
        &program,
        args,
        Some(profile),
        secret_stdin(&request),
        emit,
    )?;
    services.attach_plugins(&started, used, plugin_host);
    if let Some(handle) = services.lock().get_mut(&started) {
        handle.obs = request.obs.is_some();
        handle.streamlabs = request.streamlabs.is_some();
        if let Some(twitch) = &request.twitch {
            handle.twitch_user = Some(twitch.user_id.clone());
            handle.twitch_client_id = Some(twitch.client_id.to_string());
        }
    }
    Ok(started)
}

/// The child's stdin lines, in the order `masterhub-service` reads them: the
/// OBS password line (with `--obs-password-stdin`), then the Streamlabs token
/// line (with `--streamlabs-token-stdin`), then the Twitch access and refresh
/// token lines (with `--twitch-token-stdin`). Each is present exactly when its
/// flag is, and none can contain a newline, so the lines are unambiguous.
fn secret_stdin(request: &StartRequest) -> Option<Vec<u8>> {
    let obs = crate::obs::password_stdin(request.obs.as_ref());
    let streamlabs = crate::streamlabs::token_stdin(request.streamlabs.as_ref());
    let twitch = crate::twitch::tokens_stdin(request.twitch.as_ref());
    let mut lines = Vec::new();
    for part in [obs, streamlabs, twitch].into_iter().flatten() {
        lines.extend(part);
    }
    (!lines.is_empty()).then_some(lines)
}

/// Starts a feed (`start` registers it) only if no service owns its path,
/// atomically with service starts: a service start in progress finishes,
/// and registers, before the check runs, and none starts during `start`.
pub fn start_feed_checked(
    services: &Services,
    source: &feed::FeedSource,
    start: impl FnOnce() -> Result<String, String>,
) -> Result<String, String> {
    let _claim = services.claim();
    check_feed_allowed(services, source)?;
    start()
}

/// A read-only live feed may not open an interface a service owns.
pub fn check_feed_allowed(services: &Services, source: &feed::FeedSource) -> Result<(), String> {
    if let feed::FeedSource::Live { path_hex } = source {
        let service_id = service_id(path_hex)?;
        if services.is_running(&service_id) {
            return Err(format!(
                "service {service_id} is using this device; stop it before starting a feed"
            ));
        }
    }
    Ok(())
}

/// Lighting writes may not open an interface a service owns either: a run
/// holds its module in software mode and draws on it, and a lighting write
/// would fight the run's own mode changes.
pub fn check_lighting_allowed(services: &Services, targets: &[String]) -> Result<(), String> {
    for path_hex in targets {
        let service_id = service_id(path_hex)?;
        if services.is_running(&service_id) {
            return Err(format!(
                "service {service_id} is using this device; stop it before changing its lighting"
            ));
        }
    }
    Ok(())
}

/// Splits lighting targets for a per-LED write or read: the ones a run holds, which are reached through that run's
/// control channel (it owns the module's handle), and the free ones, which the app opens itself.
pub fn split_held(
    services: &Services,
    targets: &[String],
) -> Result<(Vec<Arc<ControlPipe>>, Vec<String>), String> {
    let mut held = Vec::new();
    let mut free = Vec::new();
    for path_hex in targets {
        match services.control(&service_id(path_hex)?) {
            Some(pipe) => held.push(pipe),
            None => free.push(path_hex.clone()),
        }
    }
    Ok((held, free))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_profiles;
    use std::io::Cursor;

    #[test]
    fn bounded_lines_truncate_without_losing_the_next_line() {
        let mut input = vec![b'a'; 20];
        input.extend_from_slice(b"\nshort\r\nlast");
        let mut reader = BufReader::with_capacity(4, Cursor::new(input));
        let mut line = Vec::new();
        assert_eq!(
            read_line_bounded(&mut reader, 8, &mut line).unwrap(),
            Some(true)
        );
        assert_eq!(line, b"aaaaaaaa");
        assert_eq!(
            read_line_bounded(&mut reader, 8, &mut line).unwrap(),
            Some(false)
        );
        assert_eq!(line, b"short\r");
        assert_eq!(
            read_line_bounded(&mut reader, 8, &mut line).unwrap(),
            Some(false)
        );
        assert_eq!(line, b"last");
        assert_eq!(read_line_bounded(&mut reader, 8, &mut line).unwrap(), None);
    }

    #[test]
    fn records_pass_json_through_and_wrap_everything_else_as_raw() {
        let record = record_payload("service:41", br#"{"type":"event","n":[1]}"#, false);
        assert_eq!(
            record.unwrap().record,
            serde_json::json!({"type":"event","n":[1]})
        );
        let raw = record_payload("service:41", b"not json\r", false).unwrap();
        assert_eq!(
            raw.record,
            serde_json::json!({"type":"raw","line":"not json"})
        );
        let long = "é".repeat(600);
        let raw = record_payload("service:41", long.as_bytes(), true).unwrap();
        assert_eq!(raw.record["line"].as_str().unwrap().chars().count(), 512);
        // Even valid JSON is raw once truncated.
        let raw = record_payload("service:41", b"{}", true).unwrap();
        assert_eq!(raw.record["type"], "raw");
        assert!(record_payload("service:41", b"  \r", false).is_none());
    }

    #[test]
    fn plugin_invokes_go_to_the_host_and_not_to_the_record_log() {
        let invoked = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&invoked);
        let heard = Arc::new(Mutex::new(Vec::new()));
        let events = Arc::clone(&heard);
        let keys = Arc::new(Mutex::new(Vec::new()));
        let shown = Arc::clone(&keys);
        let hooks = PluginHooks {
            usage: Arc::new(|_, _| {}),
            invoke: Arc::new(move |_service, record, _reply| {
                seen.lock().unwrap().push(record.clone())
            }),
            event: Arc::new(move |service, record| {
                events
                    .lock()
                    .unwrap()
                    .push((service.to_string(), record.clone()))
            }),
            key: Arc::new(move |service, run, record, control| {
                assert_eq!(run, 7);
                shown
                    .lock()
                    .unwrap()
                    .push((service.to_string(), record.clone()));
                // The control it carries reaches the run's control channel; this run has none.
                assert_eq!(
                    control(serde_json::json!({"type":"plugin_image_clear","plugin":"com.x.y"})),
                    Err("the run on this module has ended".into())
                );
            }),
            ended: Arc::new(|_, _| {}),
        };
        let emitted = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&emitted);
        let stdout = concat!(
            r#"{"type":"plugin_invoke","request":3,"plugin":"com.x.y","action":"a","params":{}}"#,
            "\n",
            r#"{"type":"plugin_event","plugin":"com.x.y","action":"a","params":{}}"#,
            "\n",
            r#"{"type":"plugin_check","request":4,"plugin":"com.x.y","condition":"c","params":{}}"#,
            "\n",
            r#"{"type":"plugin_key","state":"shown","page":"root","slot":3,"plugin":"com.x.y","action":"a","params":{}}"#,
            "\n",
            r#"{"type":"action_executed"}"#,
            "\n",
        );
        relay_records(
            "service:41",
            7,
            stdout.as_bytes(),
            &AtomicBool::new(false),
            &Arc::new(ControlPipe::new(None)),
            Some(&hooks),
            &move |message| {
                if let ServiceMessage::Record(record) = message {
                    log.lock().unwrap().push(record.record);
                }
            },
        );
        assert_eq!(invoked.lock().unwrap().len(), 2);
        assert_eq!(invoked.lock().unwrap()[0]["request"], 3);
        assert_eq!(invoked.lock().unwrap()[1]["type"], "plugin_check");
        assert_eq!(invoked.lock().unwrap()[1]["request"], 4);
        assert_eq!(heard.lock().unwrap().len(), 1);
        assert_eq!(heard.lock().unwrap()[0].0, "service:41");
        assert_eq!(keys.lock().unwrap().len(), 1);
        assert_eq!(keys.lock().unwrap()[0].0, "service:41");
        assert_eq!(keys.lock().unwrap()[0].1["slot"], 3);
        assert_eq!(
            *emitted.lock().unwrap(),
            [serde_json::json!({"type":"action_executed"})]
        );
    }

    #[test]
    fn a_plugin_result_carries_a_checks_value_and_a_failures_error() {
        assert_eq!(
            plugin_result(3, Ok(None)),
            serde_json::json!({"type":"plugin_result","request":3,"ok":true})
        );
        assert_eq!(
            plugin_result(4, Ok(Some(false))),
            serde_json::json!({"type":"plugin_result","request":4,"ok":true,"value":false})
        );
        assert_eq!(
            plugin_result(5, Err("offline".into())),
            serde_json::json!({"type":"plugin_result","request":5,"ok":false,"error":"offline"})
        );
    }

    #[test]
    fn only_profiles_with_a_plugin_action_ask_for_the_plugin_host() {
        let mut profile: Profile = serde_json::from_value(serde_json::json!({
            "schema_version": 5, "name": "p",
            "bindings": [{ "module":"m003k", "control":0, "gesture":"pressed", "action": {"type":"toggle_mute"} }],
        }))
        .unwrap();
        assert!(crate::plugins::plugins_used(&profile).is_empty());
        profile.bindings[0].action = serde_json::from_value(serde_json::json!({
            "type":"plugin","plugin":"com.x.y","min_version":"1.0.0","action":"a"
        }))
        .unwrap();
        assert_eq!(
            crate::plugins::plugins_used(&profile)
                .into_iter()
                .collect::<Vec<_>>(),
            ["com.x.y"]
        );
        // A plugin only ever asked a check counts too.
        profile.bindings[0].action = serde_json::from_value(serde_json::json!({
            "type":"conditional",
            "when":{"plugin":{"plugin":"com.x.z","min_version":"1.0.0","condition":"c","value":true}},
            "then":[{"type":"toggle_mute"}]
        }))
        .unwrap();
        assert_eq!(
            crate::plugins::plugins_used(&profile)
                .into_iter()
                .collect::<Vec<_>>(),
            ["com.x.z"]
        );
    }

    #[test]
    fn a_start_request_cannot_carry_display_settings() {
        let mut request = serde_json::json!({
            "profile": test_profiles::folders_json(), "path_hex": "41",
            "execute": false, "software_mode": true,
        });
        let parsed: StartRequest = serde_json::from_value(request.clone()).unwrap();
        assert_eq!(parsed.display, None);
        // Only the session driver sets them; the frontend cannot.
        request["display"] = serde_json::json!({"settings":{"enabled":true,"dial_content":"clock"},"module":"m131e"});
        let error = serde_json::from_value::<StartRequest>(request).unwrap_err();
        assert!(
            error.to_string().contains("unknown field `display`"),
            "{error}"
        );
    }

    #[test]
    fn only_profiles_with_a_profile_action_ask_for_switch_requests() {
        use serde_json::json;
        let parse = |value: serde_json::Value| {
            Profile::from_json(&serde_json::to_vec(&value).unwrap()).unwrap()
        };
        let key = json!({"type":"profile","direction":"next"});
        assert!(!uses_profile_action(&test_profiles::folders()));
        let mut flat = test_profiles::folders_json();
        flat["bindings"][0]["action"] = key.clone();
        assert!(uses_profile_action(&parse(flat)));
        let mut tile = test_profiles::folders_json();
        // A tile inside a folder page.
        tile["keypad"]["pages"][2]["slots"][1]["bindings"][0]["action"] = key.clone();
        assert!(uses_profile_action(&parse(tile)));
        let dial = parse(
            json!({"schema_version":1,"name":"Dial","bindings":[],"dial_functions":[
                {"name":"Volume","bindings":[{"gesture":"right","action":{"type":"volume","delta":5}}]},
                {"name":"Profiles","bindings":[{"gesture":"long_press","action":key}]}
            ]}),
        );
        assert!(uses_profile_action(&dial));
    }

    #[test]
    fn a_start_request_names_its_saved_profile_only_by_canonical_uuid() {
        let mut request: StartRequest = serde_json::from_value(serde_json::json!({
            "profile": test_profiles::folders_json(), "path_hex": "41",
            "execute": false, "software_mode": false,
            "profile_id": "00000000-0000-4000-8000-0000000000a1",
        }))
        .unwrap();
        assert!(check_request(&request).is_ok());
        for bad in ["../x", "00000000-0000-4000-8000-0000000000A1", ""] {
            request.profile_id = Some(bad.into());
            assert!(check_request(&request).is_err(), "{bad}");
        }
    }

    #[test]
    fn ids_args_and_execute_policy() {
        assert_eq!(service_id("4A42").unwrap(), "service:4a42");
        assert!(service_id("00").is_err());
        let args = service_args(Path::new("/p.json"), "4a", true, false, false);
        assert_eq!(
            args,
            [
                "run",
                "--profile",
                "/p.json",
                "--path-hex",
                "4a",
                "--exit-on-stdin-eof",
                "--control",
                "--execute"
            ]
            .map(OsString::from)
        );
        let args = service_args(Path::new("/p.json"), "4a", false, true, false);
        assert_eq!(
            args[args.len() - 2..],
            ["--software-mode", "--blank-on-stop"]
        );
        assert!(!args.iter().any(|arg| arg == "--execute"));
        assert!(!args.iter().any(|arg| arg == "--profile-switch-requests"));
        let args = service_args(Path::new("/p.json"), "4a", false, false, true);
        assert_eq!(args.last().unwrap(), "--profile-switch-requests");
        assert!(check_execute_supported(false).is_ok());
        assert_eq!(
            check_execute_supported(true).is_ok(),
            cfg!(target_os = "macos")
        );
        let request: StartRequest = serde_json::from_value(serde_json::json!({
            "profile": test_profiles::folders_json(), "path_hex": "41",
            "execute": false, "software_mode": false,
        }))
        .unwrap();
        assert!(!request.execute);
        // `execute` must be stated explicitly and unknown fields are refused.
        assert!(
            serde_json::from_value::<StartRequest>(serde_json::json!({
                "profile": test_profiles::folders_json(), "path_hex": "41", "software_mode": false,
            }))
            .is_err()
        );
    }

    #[test]
    fn binary_resolution_order_and_error() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let exe_dir = root.join("app/src-tauri/target/debug");
        fs::create_dir_all(&exe_dir).unwrap();
        fs::write(root.join("Cargo.toml"), "[workspace]\nmembers = []\n").unwrap();
        fs::write(root.join("app/Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();

        let error = resolve_service_binary(None, Some(&exe_dir), true).unwrap_err();
        assert!(error.contains("cargo build -p cooltek-sdk-cli --bin masterhub-service"));
        assert!(error.contains(&exe_dir.join(binary_name()).display().to_string()));
        assert!(error.contains(&root.join("target/release").display().to_string()));

        let dev = root.join("target/release").join(binary_name());
        fs::create_dir_all(dev.parent().unwrap()).unwrap();
        fs::write(&dev, b"").unwrap();
        assert_eq!(
            resolve_service_binary(None, Some(&exe_dir), true),
            Ok(dev.clone())
        );
        // Release builds never search workspaces.
        assert!(resolve_service_binary(None, Some(&exe_dir), false).is_err());

        let beside = exe_dir.join(binary_name());
        fs::write(&beside, b"").unwrap();
        assert_eq!(
            resolve_service_binary(None, Some(&exe_dir), true),
            Ok(beside.clone())
        );

        let custom = root.join("custom-service");
        fs::write(&custom, b"").unwrap();
        assert_eq!(
            resolve_service_binary(Some(custom.as_os_str()), Some(&exe_dir), true),
            Ok(custom.clone())
        );
        // Release builds ignore the override and do not suggest it.
        assert_eq!(
            resolve_service_binary(Some(custom.as_os_str()), Some(&exe_dir), false),
            Ok(beside.clone())
        );
        let error = resolve_service_binary(Some(custom.as_os_str()), None, false).unwrap_err();
        assert!(!error.contains("custom-service") && !error.contains(BINARY_ENV));
        // A missing override falls through to the next location.
        let missing = root.join("missing");
        assert_eq!(
            resolve_service_binary(Some(missing.as_os_str()), Some(&exe_dir), true),
            Ok(beside)
        );
        let error = resolve_service_binary(Some(missing.as_os_str()), None, true).unwrap_err();
        assert!(error.contains("missing") && error.contains(BINARY_ENV));
    }

    #[cfg(unix)]
    #[test]
    fn temp_profiles_are_private_and_removed_on_drop() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let directory = profile_dir(root.path());
        let snapshot = TempProfile::write(&directory, &test_profiles::folders()).unwrap();
        let other = TempProfile::write(&directory, &test_profiles::folders()).unwrap();
        assert_ne!(snapshot.path(), other.path());
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&directory), 0o700);
        assert_eq!(mode(snapshot.path()), 0o600);
        let written = Profile::from_json(&fs::read(snapshot.path()).unwrap()).unwrap();
        assert_eq!(written, test_profiles::folders());
        let path = snapshot.path().to_path_buf();
        drop(snapshot);
        assert!(!path.exists());
        let stale = other.path().to_path_buf();
        std::mem::forget(other);
        clean_stale_profiles(&directory);
        assert!(!stale.exists());
    }

    /// Fake child harness: runs `sh -c script` through the real supervisor.
    #[cfg(unix)]
    mod process {
        use super::*;

        pub fn collector() -> (Emit, Arc<Mutex<Vec<ServiceMessage>>>) {
            let messages = Arc::new(Mutex::new(Vec::new()));
            let sink = Arc::clone(&messages);
            let emit: Emit = Arc::new(move |message| sink.lock().unwrap().push(message));
            (emit, messages)
        }

        pub fn start_script(
            services: &Services,
            id: &str,
            script: &str,
            profile: Option<TempProfile>,
            emit: Emit,
        ) -> Result<String, String> {
            services.start(
                id.into(),
                false,
                Path::new("/bin/sh"),
                vec!["-c".into(), script.into()],
                profile,
                emit,
            )
        }

        pub fn statuses(messages: &Mutex<Vec<ServiceMessage>>) -> Vec<StatusPayload> {
            messages
                .lock()
                .unwrap()
                .iter()
                .filter_map(|message| match message {
                    ServiceMessage::Status(status) => Some(status.clone()),
                    ServiceMessage::Record(_) => None,
                })
                .collect()
        }

        pub fn records(messages: &Mutex<Vec<ServiceMessage>>) -> Vec<Value> {
            messages
                .lock()
                .unwrap()
                .iter()
                .filter_map(|message| match message {
                    ServiceMessage::Record(record) => Some(record.record.clone()),
                    ServiceMessage::Status(_) => None,
                })
                .collect()
        }

        pub fn states(messages: &Mutex<Vec<ServiceMessage>>) -> Vec<ServiceState> {
            statuses(messages)
                .iter()
                .map(|status| status.state)
                .collect()
        }

        pub fn wait_done(services: &Services, id: &str) {
            assert!(
                wait_until(Instant::now() + Duration::from_secs(5), || !services
                    .is_running(id)),
                "service never exited"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn child_records_are_relayed_then_exited_with_code_and_stderr_tail() {
        use process::*;
        let services = Services::default();
        let (emit, messages) = collector();
        let root = tempfile::tempdir().unwrap();
        let profile = TempProfile::write(root.path(), &test_profiles::folders()).unwrap();
        let profile_path = profile.path().to_path_buf();
        let script = r#"
            printf '{"type":"service_start"}\n'
            printf 'garbage\n'
            head -c 70000 /dev/zero | tr '\0' 'a'; printf '\n'
            printf '\n{"type":"service_end","n":2}\n'
            head -c 6000 /dev/zero | tr '\0' 'e' >&2
            printf 'fatal: boom' >&2
            exit 3
        "#;
        start_script(&services, "service:41", script, Some(profile), emit).unwrap();
        wait_done(&services, "service:41");
        let records = records(&messages);
        assert_eq!(records.len(), 4);
        assert_eq!(records[0], serde_json::json!({"type":"service_start"}));
        assert_eq!(
            records[1],
            serde_json::json!({"type":"raw","line":"garbage"})
        );
        assert_eq!(records[2]["type"], "raw");
        assert_eq!(records[2]["line"].as_str().unwrap().len(), RAW_LINE_CHARS);
        assert_eq!(records[3]["n"], 2);
        let statuses = statuses(&messages);
        assert_eq!(
            statuses.iter().map(|s| s.state).collect::<Vec<_>>(),
            [
                ServiceState::Starting,
                ServiceState::Running,
                ServiceState::Exited
            ]
        );
        let exited = statuses.last().unwrap();
        assert_eq!(exited.exit_code, Some(Some(3)));
        let tail = exited.stderr_tail.as_deref().unwrap();
        assert_eq!(tail.len(), STDERR_TAIL_BYTES);
        assert!(tail.ends_with("fatal: boom"));
        assert!(!profile_path.exists());
        // The finished id can be started again.
        let (emit, _) = collector();
        start_script(&services, "service:41", "exit 0", None, emit).unwrap();
        services.stop("service:41", STOP_GRACE).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn duplicate_start_is_rejected_without_events_and_stop_uses_sigint() {
        use process::*;
        let services = Services::default();
        let (emit, messages) = collector();
        // Like the real service: SIGINT triggers cleanup and a clean exit.
        let script = r#"trap 'printf "{\"type\":\"service_end\"}\n"; exit 0' INT
            printf '{"type":"service_start"}\n'
            while :; do sleep 0.02; done"#;
        start_script(&services, "service:42", script, None, emit).unwrap();
        let (other, other_messages) = collector();
        let error = start_script(&services, "service:42", "exit 0", None, other).unwrap_err();
        assert!(error.contains("already running"));
        assert!(other_messages.lock().unwrap().is_empty());

        thread::sleep(Duration::from_millis(100));
        let started = Instant::now();
        services.stop("service:42", STOP_GRACE).unwrap();
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(
            states(&messages),
            [
                ServiceState::Starting,
                ServiceState::Running,
                ServiceState::Stopping,
                ServiceState::Exited
            ]
        );
        assert_eq!(statuses(&messages)[3].exit_code, Some(Some(0)));
        assert_eq!(
            records(&messages).last().unwrap(),
            &serde_json::json!({"type":"service_end"})
        );
        assert!(!services.is_running("service:42"));
        services.stop("service:42", STOP_GRACE).unwrap();
        services.stop("service:unknown", STOP_GRACE).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_run_that_exits_before_its_plugins_are_attached_reports_no_usage_after_its_end() {
        use process::*;
        let services = Services::default();
        let reports = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&reports);
        let ended = Arc::new(Mutex::new(Vec::new()));
        let ends = Arc::clone(&ended);
        services.set_plugin_hooks(PluginHooks {
            usage: Arc::new(move |id: &str, used| {
                seen.lock().unwrap().push((id.to_string(), used))
            }),
            invoke: Arc::new(|_, _, _| {}),
            event: Arc::new(|_, _| {}),
            key: Arc::new(|_, _, _, _| {}),
            ended: Arc::new(move |id: &str, _run| ends.lock().unwrap().push(id.to_string())),
        });
        let (emit, _messages) = collector();
        let id = services
            .start(
                "service:44".into(),
                true,
                Path::new("/bin/sh"),
                vec!["-c".into(), "exit 0".into()],
                None,
                emit,
            )
            .unwrap();
        wait_done(&services, &id);
        // `start_service` attaches the plugins only after the start returns; the run is over by then.
        services.attach_plugins(&id, ["com.x.y".to_string()].into(), true);
        services.set_mode(&id, true).unwrap_err();
        assert_eq!(*reports.lock().unwrap(), [(id.clone(), None)]);
        // Its end is reported once, so its plugin keys are forgotten.
        assert_eq!(*ended.lock().unwrap(), [id]);
    }

    #[cfg(unix)]
    #[test]
    fn a_child_ignoring_sigint_is_killed_with_its_process_group() {
        use process::*;
        let services = Services::default();
        let (emit, messages) = collector();
        // The background sleeper models an in-flight system tool.
        let script = "trap '' INT; sleep 30 & exec sleep 30";
        start_script(&services, "service:43", script, None, emit).unwrap();
        thread::sleep(Duration::from_millis(100));
        let started = Instant::now();
        services
            .stop("service:43", Duration::from_millis(300))
            .unwrap();
        let elapsed = started.elapsed();
        assert!(elapsed >= Duration::from_millis(300));
        assert!(elapsed < Duration::from_secs(2), "stop took {elapsed:?}");
        let exited = statuses(&messages).pop().unwrap();
        assert_eq!(exited.state, ServiceState::Exited);
        // Ended by SIGKILL, so there is no exit code.
        assert_eq!(exited.exit_code, Some(None));
    }

    #[cfg(unix)]
    #[test]
    fn stop_all_closes_stdin_kills_and_removes_snapshots_without_blocking() {
        use process::*;
        let services = Services::default();
        let root = tempfile::tempdir().unwrap();
        let (emit, messages) = collector();
        let polite = TempProfile::write(root.path(), &test_profiles::folders()).unwrap();
        let polite_path = polite.path().to_path_buf();
        // Like the real service with `--exit-on-stdin-eof`: the end of stdin
        // stops it cleanly (exit 0), while a SIGINT would show as exit 3. The
        // marker proves the shell installed its trap before the stop arrives;
        // a fixed sleep is not enough on a loaded runner.
        let ready = root.path().join("polite-ready");
        start_script(
            &services,
            "service:44",
            &format!(
                "trap 'exit 3' INT; touch '{}'; cat >/dev/null; exit 0",
                ready.display()
            ),
            Some(polite),
            Arc::clone(&emit),
        )
        .unwrap();
        let stubborn = TempProfile::write(root.path(), &test_profiles::folders()).unwrap();
        let stubborn_path = stubborn.path().to_path_buf();
        // Never reads stdin, so only the SIGKILL after the grace ends it.
        start_script(
            &services,
            "service:45",
            "trap '' INT; exec sleep 30 </dev/null",
            Some(stubborn),
            emit,
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !ready.exists() {
            assert!(Instant::now() < deadline, "the polite shell never started");
            thread::sleep(Duration::from_millis(10));
        }
        thread::sleep(Duration::from_millis(100));
        let started = Instant::now();
        services.stop_all(Duration::from_millis(1000));
        assert!(started.elapsed() < Duration::from_secs(4));
        assert!(!polite_path.exists() && !stubborn_path.exists());
        wait_done(&services, "service:44");
        wait_done(&services, "service:45");
        let exits: Vec<_> = statuses(&messages)
            .into_iter()
            .filter(|status| status.state == ServiceState::Exited)
            .map(|status| (status.service_id, status.exit_code))
            .collect();
        assert!(exits.contains(&("service:44".into(), Some(Some(0)))));
        assert!(exits.contains(&("service:45".into(), Some(None))));
    }

    /// Smoke against the real binary (no device needed): `OPEN_STREAM_HUB_SERVICE=
    /// <repo>/target/debug/masterhub-service cargo test -- --ignored real_service`.
    /// An absent interface must fail after the profile snapshot was accepted.
    #[cfg(unix)]
    #[test]
    #[ignore = "needs a built masterhub-service binary"]
    fn real_service_rejects_an_absent_interface_after_loading_the_snapshot() {
        use process::*;
        let program =
            resolve_service_binary(std::env::var_os(BINARY_ENV).as_deref(), None, true).unwrap();
        let services = Services::default();
        let root = tempfile::tempdir().unwrap();
        let (emit, messages) = collector();
        let request = StartRequest {
            profile: test_profiles::folders(),
            path_hex: encode_hex(b"/no/such/opensteamhub/interface"),
            execute: false,
            software_mode: false,
            profile_id: None,
            source_profile_id: None,
            display: None,
            obs: None,
            streamlabs: None,
            twitch: None,
        };
        let id = start_service(
            &services,
            request,
            false,
            Vec::new(),
            Ok(root.path()),
            Ok(program),
            |_| Ok(()),
            emit,
        )
        .unwrap();
        wait_done(&services, &id);
        let exited = statuses(&messages).pop().unwrap();
        assert_eq!(exited.state, ServiceState::Exited);
        assert_eq!(exited.exit_code, Some(Some(1)));
        let stderr = exited.stderr_tail.unwrap();
        assert!(stderr.starts_with("masterhub-service: "), "{stderr}");
        assert!(!stderr.contains("profile"), "{stderr}");
        assert_eq!(fs::read_dir(profile_dir(root.path())).unwrap().count(), 0);
        eprintln!("real service stderr: {stderr}");
    }

    #[cfg(unix)]
    #[test]
    fn start_service_validates_stops_the_feed_and_reports_failures() {
        use process::*;
        let services = Services::default();
        let root = tempfile::tempdir().unwrap();
        let request = |execute| StartRequest {
            profile: test_profiles::folders(),
            path_hex: "4A".into(),
            execute,
            software_mode: true,
            profile_id: None,
            source_profile_id: None,
            display: None,
            obs: None,
            streamlabs: None,
            twitch: None,
        };

        // A missing binary: one `failed` status, no snapshot left behind.
        let (emit, messages) = collector();
        let error = start_service(
            &services,
            request(false),
            false,
            Vec::new(),
            Ok(root.path()),
            Err("could not find masterhub-service".into()),
            |_| panic!("the feed must not be stopped before the binary is found"),
            emit,
        )
        .unwrap_err();
        assert!(error.contains("could not find"));
        assert_eq!(
            statuses(&messages),
            [StatusPayload::failed("service:4a", false, error)]
        );

        // Spawn failure: starting, then failed.
        let (emit, messages) = collector();
        start_service(
            &services,
            request(false),
            false,
            Vec::new(),
            Ok(root.path()),
            Ok(root.path().join("no-such-binary")),
            |_| Ok(()),
            emit,
        )
        .unwrap_err();
        assert_eq!(
            states(&messages),
            [ServiceState::Starting, ServiceState::Failed]
        );
        let directory = profile_dir(root.path());
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 0);

        // A fake service that echoes its arguments as a JSON record.
        let fake = root.path().join("fake-service");
        fs::write(
            &fake,
            "#!/bin/sh\nprintf '{\"argc\":%d,\"args\":\"%s\"}\\n' \"$#\" \"$*\"\n\
             test -f \"$3\" || exit 9\n",
        )
        .unwrap();
        fs::set_permissions(&fake, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let (emit, messages) = collector();
        let mut stopped_feed = None;
        let id = start_service(
            &services,
            request(false),
            false,
            Vec::new(),
            Ok(root.path()),
            Ok(fake.clone()),
            |feed_id| {
                stopped_feed = Some(feed_id.to_string());
                Ok(())
            },
            emit,
        )
        .unwrap();
        assert_eq!(id, "service:4a");
        assert_eq!(stopped_feed.as_deref(), Some("live:4a"));
        wait_done(&services, &id);
        let record = &records(&messages)[0];
        assert_eq!(record["argc"], 9);
        let args = record["args"].as_str().unwrap();
        assert!(
            args.starts_with("run --profile ")
                && args.ends_with(
                    " --path-hex 4a --exit-on-stdin-eof --control --software-mode --blank-on-stop"
                )
        );
        assert_eq!(statuses(&messages).last().unwrap().exit_code, Some(Some(0)));
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 0);

        // Display arguments from a managed session are appended unchanged.
        let (emit, messages) = collector();
        let id = start_service(
            &services,
            request(false),
            false,
            vec![
                "--display-sync".into(),
                "--dial-content".into(),
                "clock".into(),
            ],
            Ok(root.path()),
            Ok(fake.clone()),
            |_| Ok(()),
            emit,
        )
        .unwrap();
        wait_done(&services, &id);
        let record = &records(&messages)[0];
        assert_eq!(record["argc"], 12);
        assert!(record["args"].as_str().unwrap().ends_with(
            " --path-hex 4a --exit-on-stdin-eof --control --software-mode --blank-on-stop --display-sync --dial-content clock"
        ));

        // Execute off macOS and invalid profiles fail before spawning.
        if !cfg!(target_os = "macos") {
            let (emit, messages) = collector();
            assert!(
                start_service(
                    &services,
                    request(true),
                    false,
                    Vec::new(),
                    Ok(root.path()),
                    Ok(fake.clone()),
                    |_| Ok(()),
                    emit
                )
                .is_err()
            );
            assert_eq!(states(&messages), [ServiceState::Failed]);
        }
        let mut invalid = request(false);
        invalid.profile.name.clear();
        let (emit, messages) = collector();
        assert!(
            start_service(
                &services,
                invalid,
                false,
                Vec::new(),
                Ok(root.path()),
                Ok(fake),
                |_| Ok(()),
                emit
            )
            .is_err()
        );
        assert_eq!(states(&messages), [ServiceState::Failed]);
    }

    #[cfg(unix)]
    #[test]
    fn a_feed_asked_for_between_the_feed_stop_and_the_registration_waits_and_is_refused() {
        use process::*;
        let services = Services::default();
        let root = tempfile::tempdir().unwrap();
        let fake = root.path().join("slow-service");
        fs::write(&fake, "#!/bin/sh\nsleep 2\n").unwrap();
        fs::set_permissions(&fake, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let request = StartRequest {
            profile: test_profiles::folders(),
            path_hex: "4A".into(),
            execute: false,
            software_mode: true,
            profile_id: None,
            source_profile_id: None,
            display: None,
            obs: None,
            streamlabs: None,
            twitch: None,
        };
        let opened = AtomicBool::new(false);
        let source = feed::FeedSource::Live {
            path_hex: "4a".into(),
        };
        thread::scope(|scope| {
            let mut feed = None;
            let (emit, _messages) = collector();
            let id = start_service(
                &services,
                request,
                false,
                Vec::new(),
                Ok(root.path()),
                Ok(fake.clone()),
                |_| {
                    // The app's auto-detect asks for a feed on this path
                    // right after the service stopped the old one.
                    feed = Some(scope.spawn(|| {
                        start_feed_checked(&services, &source, || {
                            opened.store(true, Ordering::SeqCst);
                            Ok("live:4a".into())
                        })
                    }));
                    thread::sleep(Duration::from_millis(100));
                    assert!(!opened.load(Ordering::SeqCst), "the feed did not wait");
                    Ok(())
                },
                emit,
            )
            .unwrap();
            // It ran only after the service was registered, and was refused.
            let error = feed.unwrap().join().unwrap().unwrap_err();
            assert!(error.contains("is using this device"), "{error}");
            assert!(!opened.load(Ordering::SeqCst));
            services.stop(&id, Duration::from_secs(1)).unwrap();
            wait_done(&services, &id);
        });
        // With no service on the path the feed starts.
        assert_eq!(
            start_feed_checked(&services, &source, || Ok("live:4a".into())),
            Ok("live:4a".into())
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_obs_password_and_streamlabs_token_reach_the_service_on_stdin_only() {
        use process::*;
        const PASSWORD: &str = "hunter2-obs-secret";
        const TOKEN: &str = "s3cret-streamlabs-token";
        let services = Services::default();
        let root = tempfile::tempdir().unwrap();
        // Reports its arguments, whether stdin held exactly the password (read
        // only when the password flag is passed) or is an open pipe with
        // nothing on it, and whether the password appears in its environment;
        // never the password. Then `cat` runs until stdin closes, like
        // `--exit-on-stdin-eof`: the fake still running later shows the pipe
        // stayed open after the password write.
        let fake = root.path().join("fake-service");
        fs::write(
            &fake,
            format!(
                "#!/bin/sh\ncase \" $* \" in\n\
                 *' --obs-password-stdin '*) IFS= read -r line; if [ \"$line\" = '{PASSWORD}' ]; then got=match; else got=other; fi ;;\n\
                 *) if [ -p /dev/stdin ]; then got=pipe; else got=other; fi ;;\n\
                 esac\n\
                 case \" $* \" in\n\
                 *' --streamlabs-token-stdin '*) IFS= read -r line; if [ \"$line\" = '{TOKEN}' ]; then token=match; else token=other; fi ;;\n\
                 *) token=none ;;\n\
                 esac\n\
                 env_hits=$(env | grep -c -e hunter2 -e s3cret)\n\
                 printf '{{\"args\":\"%s\",\"stdin\":\"%s\",\"token\":\"%s\",\"env\":%d}}\\n' \"$*\" \"$got\" \"$token\" \"$env_hits\"\n\
                 exec cat >/dev/null\n"
            ),
        )
        .unwrap();
        fs::set_permissions(&fake, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let launch = |password: Option<&str>| crate::obs::ObsLaunch {
            endpoint: cooltek_sdk_service::obs::ObsEndpoint::parse("127.0.0.1:4455").unwrap(),
            password: password.map(|password| {
                cooltek_sdk_service::obs::ObsPassword::new(password.into()).unwrap()
            }),
        };
        let streamlabs = || crate::streamlabs::StreamlabsLaunch {
            endpoint: cooltek_sdk_service::streamlabs::StreamlabsEndpoint::parse("127.0.0.1:59650")
                .unwrap(),
            token: cooltek_sdk_service::streamlabs::StreamlabsToken::new(TOKEN.into()).unwrap(),
        };
        let run = |obs: Option<crate::obs::ObsLaunch>,
                   streamlabs: Option<crate::streamlabs::StreamlabsLaunch>| {
            let (emit, messages) = collector();
            let request = StartRequest {
                profile: test_profiles::folders(),
                path_hex: "4A".into(),
                execute: false,
                software_mode: false,
                profile_id: None,
                source_profile_id: None,
                display: None,
                obs,
                streamlabs,
                twitch: None,
            };
            let id = start_service(
                &services,
                request,
                false,
                Vec::new(),
                Ok(root.path()),
                Ok(fake.clone()),
                |_| Ok(()),
                emit,
            )
            .unwrap();
            // The first record arrives, but the service keeps running: its
            // stdin pipe stays open after the password write.
            assert!(wait_until(Instant::now() + Duration::from_secs(5), || {
                !records(&messages).is_empty()
            }));
            thread::sleep(Duration::from_millis(300));
            assert!(services.is_running(&id), "stdin closed early");
            assert_eq!(records(&messages).len(), 1);
            services.stop(&id, STOP_GRACE).unwrap();
            let messages = messages.lock().unwrap().clone();
            let rendered = format!("{messages:?}");
            assert!(!rendered.contains("hunter2"), "{rendered}");
            assert!(!rendered.contains("s3cret"), "{rendered}");
            records(&std::sync::Mutex::new(messages))[0].clone()
        };
        let record = run(Some(launch(Some(PASSWORD))), None);
        assert_eq!(record["stdin"], "match");
        assert_eq!(record["env"], 0);
        assert!(
            record["args"]
                .as_str()
                .unwrap()
                .ends_with(" --path-hex 4a --exit-on-stdin-eof --control --obs-endpoint 127.0.0.1:4455 --obs-password-stdin"),
            "{record}"
        );
        // No password: the endpoint only, and stdin is still an open pipe.
        let record = run(Some(launch(None)), None);
        assert_eq!(record["stdin"], "pipe");
        assert!(
            record["args"].as_str().unwrap().ends_with(
                " --path-hex 4a --exit-on-stdin-eof --control --obs-endpoint 127.0.0.1:4455"
            ),
            "{record}"
        );
        // OBS off: no OBS arguments, and the same open stdin pipe.
        let record = run(None, None);
        assert_eq!(record["stdin"], "pipe");
        assert_eq!(record["token"], "none");
        assert!(
            record["args"]
                .as_str()
                .unwrap()
                .ends_with(" --path-hex 4a --exit-on-stdin-eof --control")
        );
        // Both: the password line first, then the token line.
        let record = run(Some(launch(Some(PASSWORD))), Some(streamlabs()));
        assert_eq!(record["stdin"], "match");
        assert_eq!(record["token"], "match");
        assert_eq!(record["env"], 0);
        assert!(
            record["args"].as_str().unwrap().ends_with(
                " --obs-endpoint 127.0.0.1:4455 --obs-password-stdin --streamlabs-endpoint 127.0.0.1:59650 --streamlabs-token-stdin"
            ),
            "{record}"
        );
        // Streamlabs alone: its token is the first line.
        let record = run(None, Some(streamlabs()));
        assert_eq!(record["token"], "match");
        assert!(
            record["args"].as_str().unwrap().ends_with(
                " --control --streamlabs-endpoint 127.0.0.1:59650 --streamlabs-token-stdin"
            ),
            "{record}"
        );
    }

    #[test]
    fn a_start_request_cannot_carry_obs_settings() {
        let mut request = serde_json::json!({"profile":test_profiles::folders(),"path_hex":"41","execute":false,"software_mode":false});
        let parsed: StartRequest = serde_json::from_value(request.clone()).unwrap();
        assert_eq!(parsed.obs, None);
        for field in [
            "obs",
            "obs_endpoint",
            "obs_password",
            "streamlabs",
            "streamlabs_endpoint",
            "streamlabs_token",
            "twitch",
            "twitch_token",
            "access_token",
        ] {
            request[field] = serde_json::json!({"endpoint":"192.168.1.2:4455"});
            let error = serde_json::from_value::<StartRequest>(request.clone()).unwrap_err();
            assert!(error.to_string().contains("unknown field"), "{error}");
            request.as_object_mut().unwrap().remove(field);
        }
    }

    #[cfg(unix)]
    #[test]
    fn grandchildren_are_killed_once_the_service_exits() {
        use process::*;
        let services = Services::default();
        let (emit, messages) = collector();
        // The service exits on its own and leaves a background tool behind.
        let script = "sleep 30 >/dev/null 2>&1 & printf '{\"pid\":%d}\\n' $!; exit 0";
        start_script(&services, "service:46", script, None, emit).unwrap();
        wait_done(&services, "service:46");
        let pid = records(&messages)[0]["pid"].as_i64().unwrap();
        let pid = libc::pid_t::try_from(pid).unwrap();
        // SAFETY: signal 0 only checks whether the process still exists.
        let alive = || unsafe { libc::kill(pid, 0) } == 0;
        assert!(
            wait_until(Instant::now() + Duration::from_secs(3), || !alive()),
            "the grandchild outlived the service"
        );
    }

    #[cfg(unix)]
    #[test]
    fn stop_many_stops_services_in_parallel() {
        use process::*;
        let services = Services::default();
        let (emit, messages) = collector();
        let ids: Vec<String> = (47..50).map(|n| format!("service:{n}")).collect();
        for id in &ids {
            start_script(
                &services,
                id,
                "trap '' INT; exec sleep 30",
                None,
                Arc::clone(&emit),
            )
            .unwrap();
        }
        thread::sleep(Duration::from_millis(100));
        let started = Instant::now();
        let stops: Vec<(String, StopKind)> = ids
            .iter()
            .zip([StopKind::Blank, StopKind::HandBack, StopKind::Blank])
            .map(|(id, kind)| (id.clone(), kind))
            .collect();
        services.stop_many(&stops, Duration::from_millis(400));
        let elapsed = started.elapsed();
        // Serially this would take at least 1.2 s.
        assert!(elapsed < Duration::from_millis(1_100), "took {elapsed:?}");
        assert!(services.running_ids().is_empty());
        let stopping = states(&messages)
            .into_iter()
            .filter(|state| *state == ServiceState::Stopping)
            .count();
        assert_eq!(stopping, 3);
    }

    #[cfg(unix)]
    #[test]
    fn nothing_starts_once_stop_all_began() {
        use process::*;
        let services = Services::default();
        services.stop_all(Duration::from_millis(10));
        assert!(services.is_closed());
        let (emit, messages) = collector();
        let error = start_script(&services, "service:50", "exit 0", None, emit).unwrap_err();
        assert_eq!(error, SHUTTING_DOWN);
        assert!(messages.lock().unwrap().is_empty());
        let root = tempfile::tempdir().unwrap();
        let (emit, messages) = collector();
        let request = StartRequest {
            profile: test_profiles::folders(),
            path_hex: "4A".into(),
            execute: false,
            software_mode: false,
            profile_id: None,
            source_profile_id: None,
            display: None,
            obs: None,
            streamlabs: None,
            twitch: None,
        };
        let error = start_service(
            &services,
            request,
            false,
            Vec::new(),
            Ok(root.path()),
            Ok(PathBuf::from("/bin/sh")),
            |_| panic!("no feed is stopped during shutdown"),
            emit,
        )
        .unwrap_err();
        assert_eq!(error, SHUTTING_DOWN);
        assert!(messages.lock().unwrap().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_live_feed_is_refused_while_a_service_owns_the_interface() {
        use process::*;
        let services = Services::default();
        let live = |path_hex: &str| feed::FeedSource::Live {
            path_hex: path_hex.into(),
        };
        assert!(check_feed_allowed(&services, &live("4A")).is_ok());
        let (emit, _) = collector();
        start_script(&services, "service:4a", "exec sleep 30", None, emit).unwrap();
        let error = check_feed_allowed(&services, &live("4A")).unwrap_err();
        assert!(error.contains("service:4a"), "{error}");
        assert!(check_feed_allowed(&services, &live("4B")).is_ok());
        assert!(
            check_feed_allowed(
                &services,
                &feed::FeedSource::Demo {
                    demo: replay::DemoKind::Dial
                }
            )
            .is_ok()
        );
        assert!(check_feed_allowed(&services, &live("00")).is_err());
        services
            .stop("service:4a", Duration::from_millis(200))
            .unwrap();
        assert!(check_feed_allowed(&services, &live("4A")).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn a_running_service_answers_control_requests_and_they_stay_out_of_the_record_log() {
        use process::*;
        let services = Services::default();
        let (emit, messages) = collector();
        // Answers each request line with a `control_result` carrying the same id, until stdin closes.
        let script = r#"while IFS= read -r line; do id=$(printf '%s' "$line" | sed 's/.*"id":\([0-9]*\).*/\1/'); case "$line" in *refuse*) printf '{"type":"control_result","id":%s,"ok":false,"error":"no"}\n' "$id";; *) printf '{"type":"control_result","id":%s,"ok":true,"seen":1}\n' "$id";; esac; done"#;
        start_script(&services, "service:4a", script, None, emit).unwrap();
        let pipe = services
            .control("service:4a")
            .expect("the run is controllable");
        let answer = pipe
            .request(
                serde_json::json!({"type":"led_state"}),
                Duration::from_secs(5),
            )
            .unwrap();
        assert_eq!(answer["seen"], 1);
        let error = pipe
            .request(serde_json::json!({"type":"refuse"}), Duration::from_secs(5))
            .unwrap_err();
        assert_eq!(error, "no");
        // Answers are not relayed as records.
        assert!(
            records(&messages)
                .iter()
                .all(|record| record["type"] != "control_result")
        );
        let (held, free) = split_held(&services, &["4a".to_string(), "4b".to_string()]).unwrap();
        assert_eq!(held.len(), 1);
        assert_eq!(free, ["4b".to_string()]);
        services.stop("service:4a", STOP_GRACE).unwrap();
        // After the run, there is nothing to ask.
        assert!(services.control("service:4a").is_none());
        assert!(
            pipe.request(
                serde_json::json!({"type":"led_state"}),
                Duration::from_millis(200)
            )
            .is_err()
        );
    }

    #[cfg(unix)]
    #[test]
    fn lighting_writes_are_refused_while_a_service_owns_the_interface() {
        use process::*;
        let services = Services::default();
        assert!(check_lighting_allowed(&services, &["4a".into(), "4b".into()]).is_ok());
        let (emit, _) = collector();
        start_script(&services, "service:4a", "exec sleep 30", None, emit).unwrap();
        let error = check_lighting_allowed(&services, &["4a".into()]).unwrap_err();
        assert!(error.contains("service:4a"), "{error}");
        assert!(error.contains("lighting"), "{error}");
        // Any target owned by a run refuses the whole write: a partial apply
        // would light some dials and leave others untouched.
        let error = check_lighting_allowed(&services, &["4b".into(), "4a".into()]).unwrap_err();
        assert!(error.contains("service:4a"), "{error}");
        services
            .stop("service:4a", Duration::from_millis(200))
            .unwrap();
        assert!(check_lighting_allowed(&services, &["4a".into()]).is_ok());
    }
    #[cfg(unix)]
    #[test]
    fn control_deadline_covers_backpressure_and_a_partial_line_breaks_the_channel() {
        let mut child = Command::new("sh")
            .args(["-c", "exec sleep 5"])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let control = ControlPipe::new(child.stdin.take());
        let stops = Arc::new(AtomicU64::new(0));
        let counted = Arc::clone(&stops);
        let _ = control.on_broken.set(Box::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        }));
        let body = serde_json::json!({"type":"profile","profile":{"name":"x".repeat(47 * 1024)}});
        let start = Instant::now();
        for _ in 0..3 {
            assert!(
                control
                    .request(body.clone(), Duration::from_millis(30))
                    .is_err()
            );
        }
        let elapsed = start.elapsed();
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(
            elapsed < Duration::from_secs(1),
            "pipe write exceeded its deadline: {elapsed:?}"
        );
        // A partial frame breaks the channel for good and stops the run once, but leaves stdin open: closing it
        // would be the Quit stop, which hands the module back to hardware mode.
        assert!(control.broken.load(Ordering::SeqCst));
        assert_eq!(stops.load(Ordering::SeqCst), 1);
        assert!(
            control.stdin.lock().unwrap().is_some(),
            "a failed write must not close stdin"
        );
        assert!(control.waiters.lock().unwrap().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_blank_stop_sends_sigint_and_a_hand_back_stop_closes_stdin() {
        use process::*;
        let services = Services::default();
        // Exit 3 on SIGINT, 0 on the end of stdin: the exit code says which stop arrived.
        // `cat` runs in the background on the script's own stdin, so `wait` returns at once on SIGINT.
        let script = "trap 'exit 3' INT; printf '{\"type\":\"service_start\"}\\n'; cat <&0 >/dev/null & wait $!; exit 0";
        for (kind, code) in [(StopKind::Blank, 3), (StopKind::HandBack, 0)] {
            let (emit, messages) = collector();
            start_script(&services, "service:4b", script, None, emit).unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            while records(&messages).is_empty() {
                assert!(Instant::now() < deadline, "the script never started");
                thread::sleep(Duration::from_millis(10));
            }
            services.stop_as("service:4b", STOP_GRACE, kind).unwrap();
            assert_eq!(
                statuses(&messages).last().unwrap().exit_code,
                Some(Some(code)),
                "{kind:?}"
            );
            assert!(states(&messages).contains(&ServiceState::Stopping));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_broken_control_channel_stops_the_run_with_sigint_not_by_closing_stdin() {
        use process::*;
        let services = Services::default();
        let (emit, messages) = collector();
        // Never reads stdin, so control requests fill the pipe. SIGINT is the Stop path the session manager's
        // restart needs (exit 0); a closed stdin is never noticed by this script.
        let script = r#"trap 'printf "{\"type\":\"interrupted\"}\n"; exit 0' INT
            printf '{"type":"service_start"}\n'
            while :; do sleep 0.02; done"#;
        start_script(&services, "service:46", script, None, emit).unwrap();
        thread::sleep(Duration::from_millis(100));
        let control = services.control("service:46").unwrap();
        let body = serde_json::json!({"type":"profile","profile":{"name":"x".repeat(47 * 1024)}});
        let mut failed = false;
        for _ in 0..4 {
            failed |= control
                .request(body.clone(), Duration::from_millis(30))
                .is_err();
        }
        assert!(failed);
        wait_done(&services, "service:46");
        assert!(
            records(&messages)
                .iter()
                .any(|record| record["type"] == "interrupted")
        );
        assert!(states(&messages).contains(&ServiceState::Stopping));
        assert_eq!(statuses(&messages).last().unwrap().exit_code, Some(Some(0)));
    }

    #[test]
    fn control_deadline_also_covers_waiting_for_the_writer_lock() {
        let control = ControlPipe::new(None);
        let _held = control.stdin.lock().unwrap();
        let start = Instant::now();
        assert!(
            control
                .request(
                    serde_json::json!({"type":"mode","execute":false}),
                    Duration::from_millis(20)
                )
                .is_err()
        );
        assert!(start.elapsed() < Duration::from_secs(1));
        assert!(control.waiters.lock().unwrap().is_empty());
    }
    #[cfg(unix)]
    #[test]
    fn portable_control_writer_does_not_pin_the_caller_on_a_full_pipe() {
        let mut child = Command::new("sh")
            .args(["-c", "exec sleep 5"])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take();
        let start = Instant::now();
        let result = write_control_threaded(
            &mut stdin,
            vec![b'x'; 128 * 1024],
            start + Duration::from_millis(30),
        );
        let elapsed = start.elapsed();
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(result.is_err());
        assert!(stdin.is_none());
        assert!(
            elapsed < Duration::from_secs(1),
            "writer exceeded its deadline: {elapsed:?}"
        );
    }
}
