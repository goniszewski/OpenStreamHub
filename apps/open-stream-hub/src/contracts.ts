export type ServiceModule = 'm003k' | 'm131e' | 'm4315' | 'm005s' | 'm032le';
export type Gesture = 'clockwise' | 'counter_clockwise' | 'pressed' | 'released' | 'right' | 'left' | 'short_press' | 'long_press' | 'position_changed' | 'up' | 'down';
export type ReplayKind = 'knobs' | 'dial' | 'keys' | 'faders' | 'rollers';
export interface PositionValue { type: 'position'; raw: number; maximum: number }
export type Modifier = 'command' | 'control' | 'option' | 'shift';
// A hardware media key a 'shortcut' can send (MEDIA_KEYS in profile.rs). No virtual key code, so it
// never combines with modifiers and cannot be a macro key.
export type MediaKey = 'play_pause' | 'next_track' | 'previous_track';
// One recorded keystroke of a macro: the key held down and released, the modifiers held while it is
// down, the wait before it and how long it stays down (MacroStep in profile.rs).
export interface MacroStep { key: string; modifiers: Modifier[]; delay_before_ms: number; hold_ms: number }
export type MediaCommand = 'play_pause' | 'next_track' | 'previous_track' | 'stop';
export type SystemCommand = 'undo' | 'redo' | 'screenshot';
// The terminal app a 'terminal_command' opens a window of (TerminalApp in profile.rs): a closed set.
export type TerminalApp = 'terminal' | 'iterm2';
// The neighbouring saved profile a 'profile' action asks for. The OpenStreamHub session manager resolves it.
export type ProfileDirection = 'next' | 'previous';
// End sound of a 'timer' action: a closed set of macOS system sounds (TimerSound in profile.rs). Absent means glass.
export type TimerSound = 'basso' | 'blow' | 'bottle' | 'frog' | 'funk' | 'glass' | 'hero' | 'morse' | 'ping' | 'pop'
  | 'purr' | 'sosumi' | 'submarine' | 'tink' | 'none';
// One plugin parameter value: text (also a choice's id), a number or a bool (PluginValue in plugin.rs).
export type PluginValue = string | number | boolean;
export interface PluginAction {
  type: 'plugin'; plugin: string; min_version: string; action: string;
  params?: Record<string, PluginValue>; variables?: string[];
}
// A check one of a plugin's manifest conditions answers when an if / else runs (Condition::Plugin in profile.rs): the
// fields of a plugin action, the condition's id for the action's, and the answer it holds for. params and variables
// follow the plugin action rules (omitted when empty). Never a key-face test: faces take variable-only conditions.
export interface PluginCondition {
  plugin: string; min_version: string; condition: string;
  params?: Record<string, PluginValue>; variables?: string[]; value: boolean;
}
// One step of a multi_action: any executable action except another multi_action.
export type StepAction =
  | { type: 'volume'; delta: number }
  | { type: 'toggle_mute' }
  // key: one ASCII letter, digit or space, or a named key (see namedKeys in action-model.ts).
  | { type: 'shortcut'; key: string; modifiers: Modifier[] }
  | { type: 'launch_app'; bundle_id: string }
  | { type: 'set_volume'; percent: number }
  | { type: 'open_url'; url: string }
  // Runs one executable directly (no shell, no terminal window) and waits for it to exit: an absolute or ~/ path, up to
  // 32 arguments passed as they are, and a starting folder (the home folder when omitted). args and directory are
  // omitted, never empty lists or null. Allowed as a multi_action or conditional step. With variables (omitted when off),
  // {{name}} references to declared variables in the arguments are filled in when the key is pressed.
  | { type: 'run_program'; program: string; args?: string[]; directory?: string; variables?: boolean }
  // Asks a plugin (a separate program the app runs while a Live profile uses it) to perform one of its manifest's
  // actions, and waits for the answer. plugin is the manifest's reverse-DNS id; params are checked against the manifest
  // by the app; variables lists the text parameters whose {{name}} references are filled in when pressed (only ones the
  // manifest allows). params and variables are omitted when empty. Allowed as a multi_action or conditional step.
  | PluginAction
  | { type: 'media'; command: MediaCommand }
  | { type: 'system'; command: SystemCommand }
  // press_enter may be omitted in JSON (defaults to false); the service always writes it.
  | { type: 'text'; text: string; press_enter?: boolean }
  // Switches the OBS program scene over the local OBS WebSocket. The endpoint and password are app settings, never
  // part of a profile.
  | { type: 'obs_scene'; scene: string }
  // Start, stop or toggle the OBS virtual camera, or the replay buffer (also: save it), over the same local OBS
  // WebSocket. No names are involved; the op is a closed set (ObsOutputOp, ObsReplayBufferOp in profile.rs).
  | { type: 'obs_virtual_camera'; op: ObsOutputOp }
  | { type: 'obs_replay_buffer'; op: ObsReplayBufferOp }
  // Going live or ending a broadcast (obs_stream), and the recording including pause and resume (obs_record).
  | { type: 'obs_stream'; op: ObsOutputOp; confirm?: ObsConfirm }
  | { type: 'obs_record'; op: ObsRecordOp }
  // Studio mode, its transition, a source filter and a source's visibility in a scene. The names are exact OBS names
  // (the same rules as obs_scene.scene).
  | { type: 'obs_studio_mode'; op: ObsSwitchOp }
  | { type: 'obs_transition' }
  // Saves a PNG of the program scene into ~/Pictures (a fixed place; a profile cannot name a path).
  | { type: 'obs_screenshot' }
  | { type: 'obs_filter'; source: string; filter: string; op: ObsSwitchOp }
  | { type: 'obs_source_visibility'; scene: string; source: string; op: ObsSwitchOp }
  // Switch the OBS scene collection or OBS profile by exact name. OBS reloads, which can interrupt a live output.
  | { type: 'obs_scene_collection'; name: string }
  | { type: 'obs_profile'; name: string }
  // Set an OBS input's volume to a position on OBS's own slider (0 is silent, 100 is unity gain, 0 dB; the scale is OBS's logarithmic taper, not linear). The input is an exact OBS name.
  | { type: 'obs_set_input_volume'; input: string; percent: number }
  // Mute an input, step its volume by dB (held between -100 and 0 dB), or play/pause/restart/stop a media source.
  | { type: 'obs_input_mute'; input: string; op: ObsMuteOp }
  | { type: 'obs_adjust_input_volume'; input: string; step_db: number }
  | { type: 'obs_media_source'; input: string; op: ObsMediaOp }
  // Streamlabs Desktop over its local Remote Control API (the endpoint and API token are app settings, never part of a
  // profile). Record, stream and studio mode are toggles; the transition runs the studio-mode transition. Scenes,
  // collections, items and audio sources are exact names with the OBS name rules, resolved to Streamlabs ids at run time.
  | { type: 'streamlabs_record' }
  | { type: 'streamlabs_stream'; confirm?: ObsConfirm }
  | { type: 'streamlabs_studio_mode' }
  | { type: 'streamlabs_transition' }
  // collection is omitted (never null or empty) for the active scene collection; a named one is loaded first.
  | { type: 'streamlabs_scene'; scene: string; collection?: string }
  | { type: 'streamlabs_source_visibility'; scene: string; source: string; op: StreamlabsVisibilityOp }
  | { type: 'streamlabs_audio'; source: string; op: StreamlabsAudioOp }
  // Twitch actions over the Twitch Helix API for the signed-in user's own channel (POST /helix/chat/messages and the
  // other Helix endpoints in crates/cooltek-sdk-service/src/twitch.rs). The application client id and the OAuth tokens
  // are app settings, never part of a profile: bring-your-own-app (no client id or secret ships with OpenStreamHub),
  // signed in with the device code flow; the tokens live in the macOS Keychain only. A run without them reports the
  // action as unavailable. category and description are omitted (never null or empty) when unused.
  | { type: 'twitch_chat_message'; message: string }
  | { type: 'twitch_clear_chat' }
  | { type: 'twitch_emote_mode'; op: TwitchModeOp }
  | { type: 'twitch_followers_mode'; op: TwitchModeOp; duration_minutes: number }
  | { type: 'twitch_slow_mode'; op: TwitchModeOp; duration_seconds: number }
  | { type: 'twitch_subscriber_mode'; op: TwitchModeOp }
  | { type: 'twitch_shield_mode'; op: TwitchModeOp }
  | { type: 'twitch_play_ad'; length_seconds: number }
  | { type: 'twitch_set_stream_info'; title: string; category?: string }
  | { type: 'twitch_create_stream_marker'; description?: string }
  | { type: 'twitch_create_clip' }
  | { type: 'twitch_open_last_clip' }
  // The profile's own variables (declared in Profile.variables): set one, flip a bool, or add to a number (a result past the limits stops there).
  | { type: 'set_variable'; name: string; value: VariableValue }
  | { type: 'toggle_variable'; name: string }
  | { type: 'add_to_variable'; name: string; amount: number };
// A variable's value is its kind: a bool, a whole number (-1 000 000 to 1 000 000) or text (up to 64 bytes). VariableValue in profile.rs.
export type VariableValue = boolean | number | string;
export type VariableKind = 'bool' | 'number' | 'text';
// Declared in the profile; the value is where it starts when the service starts. Kept across key presses, per module process.
export interface Variable { name: string; value: VariableValue }
export type ObsSwitchOp = 'toggle' | 'on' | 'off';
// With press_twice a key must be pressed twice within three seconds; only a key's own action, not a multi-action step.
export type ObsConfirm = 'press_twice';
export type ObsMuteOp = 'toggle' | 'mute' | 'unmute';
export type ObsMediaOp = 'play_pause' | 'play_stop' | 'play_restart' | 'stop';
export type ObsOutputOp = 'toggle' | 'start' | 'stop';
export type ObsReplayBufferOp = ObsOutputOp | 'save';
export type ObsRecordOp = ObsOutputOp | 'pause' | 'resume' | 'toggle_pause';
// StreamlabsVisibilityOp and StreamlabsAudioOp in profile.rs. The audio op is a one-key object: set the fader to 0-100 %,
// step it by a nonzero -100 to 100 % (held between 0 and 100), or mute, unmute or toggle the source.
export type StreamlabsVisibilityOp = 'toggle' | 'show' | 'hide';
export type StreamlabsAudioOp = { set: number } | { adjust: number } | { mute: ObsMuteOp };
// TwitchModeOp in profile.rs: what a twitch chat-mode or shield-mode action does to a setting that is either on or
// off. `toggle` reads the current state from Twitch first (PATCH /helix/chat/settings, GET for shield mode).
export type TwitchModeOp = 'toggle' | 'on' | 'off';
// The state a conditional tests (Condition in profile.rs): one key with a value, or all/any of several. The first four read an OBS output and
// need the OBS connection; the last two read the default output of this Mac.
export type Condition = LeafCondition | { all: Condition[] } | { any: Condition[] };
// `all` (AND) and `any` (OR) combine 2 to 8 conditions and nest in each other (3 levels, 16 tests in all).
export type LeafCondition =
  | { obs_streaming: boolean }
  | { obs_recording: boolean }
  | { obs_virtual_camera: boolean }
  | { obs_replay_buffer: boolean }
  | { output_muted: boolean }
  | { output_volume_at_least: number }
  // A timer countdown started by this module's bindings is running.
  | { timer_running: boolean }
  // The frontmost application has this bundle identifier (read on this Mac when the key is pressed).
  | { focused_app: string }
  | { variable_is: { name: string; value: VariableValue } }
  | { variable_at_least: { name: string; value: number } }
  // Asks an enabled plugin when the key is pressed (Live only); a failed check fails the press.
  | { plugin: PluginCondition };
export type BranchStep = StepAction | ConditionalAction;
export interface ConditionalAction { type: 'conditional'; when: Condition; then: BranchStep[]; else?: BranchStep[] }
export type BindingAction =
  | StepAction
  | { type: 'multi_action'; actions: StepAction[] }
  // Tests one condition when pressed, then runs the `then` steps (1-8) or the `else` steps (0-8, omitted when empty).
  // Steps follow the multi_action rules; a conditional may also be a step of another conditional (3 levels, 32 steps in all).
  | ConditionalAction
  // A recorded sequence of keystrokes with waits and holds (bounded: 1–64 steps, ≤30 s in total).
  // Never a multi_action step: a macro is already a timed sequence.
  | { type: 'macro'; steps: MacroStep[] }
  // Never a multi_action step: the switch stops the running service, so later steps could not run.
  | { type: 'profile'; direction: ProfileDirection }
  // A countdown in the running service; pressing the same binding again cancels it. Never a multi_action step.
  | { type: 'timer'; seconds: number; label?: string; sound?: TimerSound }
  // Opens a new window of Terminal or iTerm2 and runs one command line there (`cd <directory> && <command>` when a
  // directory is set; directory is omitted, never empty or null, otherwise). Never a multi_action or conditional step.
  | { type: 'terminal_command'; app: TerminalApp; command: string; directory?: string }
  | { type: 'volume_from_position' }
  | { type: 'mic_input_volume_from_position' }
  // Fader-only: each position change sets the named OBS input's volume (obs_set_input_volume with the fader's percentage).
  | { type: 'obs_input_volume_from_position'; input: string };
export type FaderTemplate = Extract<BindingAction, { type: 'volume_from_position' | 'mic_input_volume_from_position' | 'obs_input_volume_from_position' }>;
export type Action = Exclude<BindingAction, FaderTemplate>;
export interface Binding {
  module: ServiceModule;
  control: number;
  gesture: Gesture;
  serial_number?: string;
  action: BindingAction;
}
export interface KeypadBinding { gesture: 'pressed' | 'released'; serial_number?: string; action: Action }
// A face an action tile shows while `when` holds (KeyFace in keypad.rs): the first of up to 8 that holds wins, none shows
// the normal face. `when` tests variables only; a face needs a label or a background (hex, as KeyArtworkDesignSpec).
export interface KeyFace { when: Condition; label?: string; background?: string }
export type KeypadSlot = { type: 'action'; label: string; bindings: KeypadBinding[]; faces?: KeyFace[] } | { type: 'folder'; page_id: string } | null;
export interface KeyArtworkFrame { jpeg_base64: string; delay_ms: number }
// The icon-and-label design a key's artwork was prepared from, stored so the studio reopens
// with it (absent for uploaded images). Pure metadata: nothing drawn reads it. icon_id is a
// catalog id or `app:<bundle id>`, absent or null for text only; text_colour, icon_colour and
// background are hex as typed (`#rgb`/`rgb`/`#rrggbb`/`rrggbb`).
export interface KeyArtworkDesignSpec {
  icon_id?: string | null; text: string; text_size: number; icon_size?: number; align: 'top' | 'middle' | 'bottom';
  text_colour: string; icon_colour: string; background: string;
  // true on artwork the app drew by itself (an app's icon, a site's globe), false once the studio saved the design; absent on older artwork.
  auto?: boolean;
}
/** loop_count: zero is infinite; positive values are total plays. */
export interface KeyArtwork { frames: KeyArtworkFrame[]; loop_count: number; design?: KeyArtworkDesignSpec }
export interface KeypadPage { id: string; name: string; slots: KeypadSlot[]; artwork?: Record<string, KeyArtwork> }
// Dial function bindings (m131e only): short press cycles functions, so only these gestures are bound.
export interface DialBinding { gesture: 'right' | 'left' | 'long_press'; serial_number?: string; action: Action }
export interface DialFunction { name: string; bindings: DialBinding[] }
// What the M131E dial screen shows while the profile runs and the app drives the display. The values match the
// masterhub-service --dial-content spellings; 'image' shows the picture in DialDisplay.image. Absent means the
// default: the active function's name, or the analog clock for a profile with nothing on the dial.
export type DialDisplayContent = 'off' | 'function' | 'clock' | 'analog_clock' | 'cpu' | 'image';
// The picture the custom face was made from and how it was fitted, so the look can be changed after a reopen.
export interface DialSource { image: string; fit: 'contain' | 'cover' | 'stretch'; quarter_turns: number; background: [number, number, number] }
// A GIF prepared for the dial: 2 to 30 frames of 240×240 JPEG, each shown at least as long as it takes to send: 66, 100 or 150 ms by frame size. The first equals
// DialDisplay.image. loop_count 0 loops forever; a positive count is the number of plays, then the last frame holds.
export interface DialAnimationFrame { jpeg_base64: string; delay_ms: number }
export interface DialAnimation { frames: DialAnimationFrame[]; loop_count: number }
export interface DialDisplay { content: DialDisplayContent; image?: string; source?: DialSource; animation?: DialAnimation }
// dial_functions and dial_display are edited in the dial editor of the inspector or imported; edit paths that do not
// touch them must carry them through untouched.
// How bright the module screens are while the profile runs and the app drives them, in percent (10 to 100); a screen left
// out is at full brightness. Mirrors ScreenBrightness in crates/cooltek-sdk-service/src/profile.rs.
export interface ScreenBrightness { keys?: number; dial?: number }
// Profile file schemas this version reads (1 flat bindings; 2 keypad pages; 3 the same layout; 4 adds the conditional action; 5 current, the one it writes, adds variables). Mirrors
// Profile::OLDEST_SCHEMA and CURRENT_SCHEMA in crates/cooltek-sdk-service/src/profile.rs; a profile from a newer
// version is refused with a message saying so.
export const oldestSchema = 1;
export const currentSchema = 5;
// The keypad is a page tree (schema 2 and later) rather than flat bindings (schema 1).
export const usesKeypadPages = (profile: Pick<Profile, 'schema_version'>): boolean => profile.schema_version >= 2;
export interface Profile { schema_version: number; name: string; bindings: Binding[]; keypad?: { pages: KeypadPage[] }; dial_functions?: DialFunction[]; dial_display?: DialDisplay; screen_brightness?: ScreenBrightness; variables?: Variable[] }
// content_hash: the backend's hash of the profile without its name; allow_imported_profile_execution names the one the
// confirmation showed.
export interface StoredProfile { id: string; profile: Profile; modified_at_ms: number; content_hash?: string }
// One earlier version of a profile kept by saving (manual or automatic), named by the moment it was saved. Restoring is a
// load plus an ordinary save, so it goes through validation, conflict protection and the imported-content flags.
// name and binding_count are null for a kept file that cannot be read as a profile.
export interface ProfileVersion { modified_at_ms: number; name: string | null; binding_count: number | null }
// dry_run_only: an imported .mhz profile that may run only as a dry run until the user allows it to execute actions
// (allow_imported_profile_execution). Stored in <app data>/imported-profiles.json, never inside the profile.
export interface ProfileSummary { id: string; name: string; binding_count: number; modified_at_ms: number; dry_run_only: boolean }
export interface ValidationResult { valid: true }

// Official MasterHUB .mhz import (import_mhz_profile; the raw file bytes are the request body). Each profile in the
// file becomes a new saved, dry-run-only profile. The report never holds a file path or a device serial: detail is a
// redacted value (a basename, scheme://host, or "<N chars>").
export type ImportOutcome = 'imported' | 'imported_lossy' | 'unbound_unsupported' | 'unbound_dangerous';
export type ImportSection = 'keypad' | 'knobs' | 'dial' | 'rollers' | 'faders';
export interface ImportReportRow { section: ImportSection; path: string; official_action: string; outcome: ImportOutcome; reason: string; detail?: string; high_risk: boolean }
export interface ImportCounts { imported: number; imported_lossy: number; unbound_unsupported: number; unbound_dangerous: number }
export interface ImportCategoryCounts extends ImportCounts { category: string }
export interface ImportReport {
  profile_name: string; source_name: string; totals: ImportCounts; categories: ImportCategoryCounts[]; actions: ImportCategoryCounts[];
  high_risk: number; warnings: string[]; rows: ImportReportRow[];
}
export interface ImportedProfile { stored: StoredProfile; report: ImportReport }
export interface MhzImportResult { profiles: ImportedProfile[]; source_sha256: string }
export interface UnreadableProfile { id: string; error: string }
// import_flags_error: the imported profile list is missing or damaged. Every profile is then dry run only until the user
// chooses "Mark all profiles as needing review" (mark_all_profiles_for_review).
export interface ProfileListing { profiles: ProfileSummary[]; unreadable: UnreadableProfile[]; import_flags_error?: string | null }
// profile is null when storage holds only unreadable profiles; they are kept for recovery.
export interface AppBootstrap { profile: StoredProfile | null; profiles: ProfileSummary[]; unreadable: UnreadableProfile[]; import_flags_error?: string | null; storage_path: string; desktop: boolean }
export interface BootstrapError { message: string; storage_path: string | null }
export interface KeypadNavigation { from_page: string; to_page: string; path: string[]; depth: number }
export interface DialFunctionSwitch { from_function: string; to_function: string; index: number; count: number }
// dial_function names the function that routed the event; dial_function_switch marks a short click that only switched functions (action is null then).
export interface ReplayEvent { timestamp_us: number; module: ServiceModule; control: number; gesture: Gesture; value?: PositionValue; serial_number: string | null; action: Action | null; page_id?: string; navigation?: KeypadNavigation; dial_function?: string; dial_function_switch?: DialFunctionSwitch }
export interface KeypadPreviewResult { path: string[]; depth: number; events: ReplayEvent[]; planned_action_count: number }
export interface ReplayResult {
  source: string;
  synthetic: true;
  status: 'completed';
  report_count: number;
  event_count: number;
  planned_action_count: number;
  events: ReplayEvent[];
  diagnostics: { timestamp_us: number; message: string }[];
}

// Live device feed (Tauri events and commands). Field names are snake_case on the wire.
export interface LiveInputEvent { timestamp_micros: number; control: number; gesture: Gesture; value?: PositionValue }
export interface DeviceInputPayload { feed_id: string; module: ServiceModule; serial_number: string | null; event: LiveInputEvent }
export type FeedState = 'running' | 'finished' | 'stopped' | 'failed';
export interface DeviceStatusPayload { feed_id: string; state: FeedState; source: 'demo' | 'live'; module: ServiceModule | null; error?: string }
// Top-left cell of a module on the 6 × 4 base; negative when the module starts beyond the top or left edge.
export interface BaseCell { col: number; row: number }
export interface LiveDevice { path_hex: string; module: ServiceModule; serial_number: string | null; base_cell?: BaseCell; base_turn?: number; port_chain?: string }
export interface DeviceInventoryPayload { devices: LiveDevice[] }
export type FeedSource = { kind: 'demo'; demo: ReplayKind } | { kind: 'live'; path_hex: string };

// Supervised masterhub-service child process (Tauri commands and events, snake_case on the wire).
// profile_id: the saved profile the run starts from unchanged (omitted for an unsaved draft). A profile key's next/previous starts there.
// source_profile_id: the saved profile the draft was opened from, also after edits; the backend refuses Execute when it is an
// imported dry-run-only profile.
export interface StartServiceRequest { profile: Profile; path_hex: string; execute: boolean; software_mode: boolean; profile_id?: string; source_profile_id?: string }
export type ServiceState = 'starting' | 'running' | 'stopping' | 'exited' | 'failed';
export interface ServiceStatusPayload { service_id: string; state: ServiceState; execute: boolean; exit_code?: number | null; error?: string; stderr_tail?: string }
export interface ServiceRecordPayload { service_id: string; record: unknown }

// Session manager (sleep/wake and reconnect for service runs). session_id is the first service_id and stays stable.
export type SessionPhase = 'running' | 'suspended' | 'waiting_for_device' | 'reconnecting' | 'needs_confirmation' | 'stopped';
// profile_switch: a focused-app rule replaced the profile; profile_action: a profile key (next/previous) did.
// profile_saved: the user saved the profile the session runs and it swapped to the saved content in place.
// start_refused: the service exited with an error before it reported service_start; the session stops without retrying.
// module_control: an automatic session ended because Module control is no longer App (or its file cannot be read).
// run_mode: the Live/Test mode was switched (or the execution guard's answer for a profile changed), so the session
// restarts with or without actions.
export type SessionReason = 'sleep' | 'device_removed' | 'service_exited' | 'start_refused' | 'user' | 'profile_switch' | 'profile_action' | 'profile_saved' | 'module_control' | 'run_mode' | 'demo';
// Set for the whole life of a session the session manager started on its own (Module control App): a dry run on the
// 15-key module or the dial when the app opened, when the module was connected, or when Module control was switched to
// App with the module connected. Absent for a user's Start.
export type SessionAutoStart = 'app_opened' | 'module_connected' | 'module_control_set';
export interface SessionStatePayload {
  session_id: string; service_id: string | null; phase: SessionPhase; reason: SessionReason | null; attempt: number; execute: boolean;
  module: ServiceModule; serial_number: string | null;
  // Bumped by every profile switch. resume_session must name the generation whose profile the user confirmed.
  profile_generation: number;
  // The profile of profile_generation: profile_id is the saved profile a switch put in place (null while the session
  // still runs the profile it was started with), profile_name its name. The runner resyncs its confirmation copy from them.
  profile_id: string | null; profile_name: string;
  // What made the latest profile switch, also when the running process took it in place (then `reason` stays null).
  profile_switch_reason?: SessionReason;
  detail?: string; next_attempt_in_ms?: number; auto_start?: SessionAutoStart;
  // Why this session runs as a dry run although the run mode is Live (the execution guard's refusal).
  auto_dry_run_reason?: string;
}

// Focused-app profile rules (stored in <app data>/focus-rules.json, never inside a profile). Opt-in: enabled is false by default.
export interface FocusRule { id: string; app_bundle_id: string; profile_id: string }
export interface FocusRules { enabled: boolean; rules: FocusRule[] }
// list_running_apps: an app with a Dock icon that is running now, by bundle id and display name.
export interface RunningApp { bundle_id: string; name: string }
// save_focus_rule argument: a null id adds a rule, an existing id edits it.
export interface FocusRuleInput { id: string | null; app_bundle_id: string; profile_id: string }
// focus://changed: rule_id and profile_id are set only when the rules are enabled and a rule matches an existing profile.
export interface FocusChangedPayload { bundle_id: string | null; rule_id: string | null; profile_id: string | null }
// switch_session_profile result: the saved profile the session now uses and its new profile generation.
export interface SwitchedProfile extends StoredProfile { profile_generation: number }
// session_profile: the profile a paused session holds for profile_generation, exactly as resume_session restarts it.
export interface HeldProfile { profile_id: string | null; profile_generation: number; profile: Profile }
// apply_saved_profile: one session the save applied to. A session with an error keeps running its previous profile;
// paused marks an executing session that will wait in needs_confirmation for the saved content.
export interface AppliedSession { session_id: string; profile_generation: number; paused: boolean; error?: string }
// apply_saved_profile result: the saved profile and every session it applies to.
export interface AppliedSavedProfile extends StoredProfile { sessions: AppliedSession[] }
// The last app other than OpenStreamHub that was frontmost. supported is false off macOS.
export interface FocusCurrentApp { supported: boolean; bundle_id: string | null }

// Module control (display_settings / set_display_settings; stored in <app data>/display-settings.json). 'app' (the
// default) runs the 15-key module and the dial in software mode with their displays in sync; 'built_in_animation'
// leaves them in the module's own mode. Read once when a profile is started, so a change applies at the next start.
// What the dial shows under 'app' is the running profile's dial_display setting, not a global one.
export type ModuleControl = 'app' | 'built_in_animation';
// run_mode: one mode for the whole app, shown by the header badge. 'live' (the default for a fresh install): a press
// runs its action (macOS only, behind the confirmations). 'test': presses are logged only, nothing happens on the Mac.
// Switching it applies to every running module; a profile imported from .mhz stays Test until it is allowed to execute.
// live_offered: whether the one-time what-will-run confirmation has been answered. False only on a fresh install, where
// automatic sessions stay dry (auto_dry_run_reason says so) until the app confirms the mode; files from before the
// field read as true, so existing users are never asked again.
// held_from: set only while the editing hold ("Switch to Test mode while editing") has Test stored on the user's behalf,
// naming the Live to restore when the editing ends — or at the next launch, when the app quit or crashed mid-edit.
export type RunMode = 'live' | 'test';
// press_feedback: whether a key on the 15-key module is drawn dimmed while it is held down (on by default).
export interface DisplaySettings { module_control: ModuleControl; run_mode: RunMode; live_offered: boolean; held_from?: 'live'; press_feedback: boolean }
// default_profile / set_default_profile: the saved profile every automatic start uses first, or null for none.
export interface DefaultProfile { profile_id: string | null }
// OBS WebSocket setting (src-tauri/src/obs.rs, <app data>/obs-settings.json). host is 127.0.0.1, ::1 or localhost.
// The password is never stored or returned: set_obs_password({ password }) stores it in the macOS Keychain (and holds it in memory) (null
// forgets it) and every reply says only whether one is set.
export type ObsHost = '127.0.0.1' | '::1' | 'localhost';
export interface ObsSettings { enabled: boolean; host: ObsHost; port: number }
export interface ObsSettingsView extends ObsSettings { password_set: boolean }
// The obs_status reply: what "Test connection" found, with one line on what to do.
export type ObsConnectionState = 'off' | 'connected' | 'not_running' | 'websocket_off' | 'wrong_port' | 'password_needed' | 'wrong_password' | 'failed';
export interface ObsConnectionView { state: ObsConnectionState; message: string }
// Streamlabs Desktop setting (src-tauri/src/streamlabs.rs, <app data>/streamlabs-settings.json), shaped like the OBS one.
// The API token is never stored or returned: set_streamlabs_token({ token }) stores it in the macOS Keychain (null forgets
// it) and every reply says only whether one is set. A run gets Streamlabs only while it is on and a token is set.
export interface StreamlabsSettings { enabled: boolean; host: ObsHost; port: number }
export interface StreamlabsSettingsView extends StreamlabsSettings { token_set: boolean }
// The streamlabs_status reply: what "Test connection" found, with one line on what to do.
export type StreamlabsConnectionState = 'off' | 'token_needed' | 'connected' | 'not_running' | 'remote_control_off' | 'wrong_port' | 'wrong_token' | 'failed';
export interface StreamlabsConnectionView { state: StreamlabsConnectionState; message: string }
// Twitch setting (src-tauri/src/twitch.rs, <app data>/twitch-settings.json): the user's OWN Twitch application client
// id (bring-your-own-app). The OAuth tokens are never stored or returned: set_twitch_tokens({ tokens }) stores them in
// the macOS Keychain as one item (null forgets them) and every reply says only whether they are set. Sign-in is the
// device code flow (twitch_sign_in_start / twitch_sign_in_poll); the device code never reaches this side.
export interface TwitchSettings { enabled: boolean; client_id: string }
export interface TwitchSettingsView extends TwitchSettings { tokens_set: boolean; user_id?: string; login?: string }
// The twitch_status reply: what "Test connection" found, with one line on what to do.
export type TwitchConnectionState = 'off' | 'client_id_needed' | 'sign_in_needed' | 'connected' | 'token_refused' | 'different_client' | 'failed';
export interface TwitchConnectionView { state: TwitchConnectionState; message: string }
// The twitch_sign_in_start reply: what the user must do at the verification URL with the code.
export interface TwitchSignInView { user_code: string; verification_uri: string; expires_in: number; interval: number }
// The twitch_sign_in_poll reply: 'done' also means the tokens were stored in the Keychain. Never the tokens.
export type TwitchSignInStatus = 'pending' | 'slow_down' | 'denied' | 'expired' | 'cancelled' | 'done';
export interface TwitchSignInPollView { status: TwitchSignInStatus; expires_in: number | null }
// The twitch_categories reply: category (game) names matching the query, exact names for twitch_set_stream_info.
// The OBS listings (obs_catalog, obs_source_filters, obs_scene_sources): what the editor pickers
// offer. Names are exact, in OBS's own order (the store sorts them for display only).
export interface ObsCatalogNames { scenes: string[]; sources: string[]; scene_collections: string[]; profiles: string[] }
// The Streamlabs listings (streamlabs_catalog, streamlabs_scene_sources), shaped like the OBS ones: exact names of the
// active collection's scenes, every scene collection and the audio sources, in Streamlabs' own order, each once, only
// names a profile can save. active_collection is null when Streamlabs names none a profile could save.
export interface StreamlabsCatalogNames { scenes: string[]; scene_collections: string[]; active_collection: string | null; audio_sources: string[] }
// One name list an OBS editor field can offer: loading, the names, or why OBS could not be asked.
export type ObsNameList = { status: 'loading' } | { status: 'ready'; names: string[] } | { status: 'failed'; error: string }

// Macro recording (src-tauri/src/recorder.rs) and its permission preflights. One recording runs at
// a time, in the editor that started it. Recording needs Input Monitoring (listen_events); replaying
// recorded keys needs Accessibility (post_events). Both are checked, never requested, here.
export type PermissionTarget = 'post_events' | 'listen_events';
export interface InputPermissions { post_events: boolean; listen_events: boolean }
// One recorded keyboard event. key is the OpenStreamHub key name (or literal character) of the
// virtual key code, or null for a key no macro can hold (the editor drops those and says so).
export interface RecordedKey {
  key: string | null; key_code: number; down: boolean;
  shift: boolean; control: boolean; option: boolean; command: boolean;
  at_ms: number;
}
export interface RecordingView { events: RecordedKey[]; elapsed_ms: number; capped: boolean }
