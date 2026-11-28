import type { Action, Binding, BindingAction, DialFunctionSwitch, Gesture, Profile, ReplayKind, ServiceModule } from './contracts';
import { appDisplayName } from './app-names';
import { english } from './i18n-react';
import { conditionLabel, keyLabel, macroDurationLabel, macroDurationMs, mediaLabels, obsMediaOpLabels, obsMuteOpLabels, obsOutputOpLabels, obsRecordOpLabels, obsReplayBufferOpLabels, obsSwitchOpLabels, profileDirectionLabels, streamlabsAudioOpLabel, streamlabsVisibilityOpLabels, systemLabels, terminalAppLabels, timerDuration, twitchModeOpLabels } from './action-model';

export type ModuleId = ServiceModule;
export type Appearance = 'system' | 'light' | 'dark';
export type Page = 'workspace' | 'lighting' | 'demos' | 'compatibility' | 'settings' | 'about';

export const appearanceStorageKey = 'open-stream-hub.appearance';

export function readAppearance(storage: Pick<Storage, 'getItem'>): Appearance {
  try {
    const saved = storage.getItem(appearanceStorageKey) ?? storage.getItem('masterhub.appearance');
    return saved === 'dark' || saved === 'light' ? saved : 'system';
  } catch { return 'system'; }
}

// Automatic saving is on unless it was turned off: an edit should survive a
// quit without a save step, and the earlier versions make it reversible.
export const autosaveStorageKey = 'open-stream-hub.autosave';

export function readAutosaveSetting(storage: Pick<Storage, 'getItem'> | null): boolean {
  try { return storage?.getItem(autosaveStorageKey) !== 'off'; } catch { return true; }
}

export function writeAutosaveSetting(storage: Pick<Storage, 'setItem'> | null, on: boolean) {
  try { storage?.setItem(autosaveStorageKey, on ? 'on' : 'off'); } catch { /* the toggle still works for this session */ }
}

// "Switch to Test mode while editing" is on unless it was turned off: it is
// the safe choice, and the badge always says when it is holding the mode.
export const testWhileEditingStorageKey = 'open-stream-hub.test-while-editing';

export function readTestWhileEditingSetting(storage: Pick<Storage, 'getItem'> | null): boolean {
  try { return storage?.getItem(testWhileEditingStorageKey) !== 'off'; } catch { return true; }
}

export function writeTestWhileEditingSetting(storage: Pick<Storage, 'setItem'> | null, on: boolean) {
  try { storage?.setItem(testWhileEditingStorageKey, on ? 'on' : 'off'); } catch { /* the toggle still works for this session */ }
}

// "Check permissions on launch" is on unless it was turned off: a missing macOS
// permission otherwise shows up later as an action that silently does nothing.
export const permissionCheckStorageKey = 'open-stream-hub.permission-check';

export function readPermissionCheckSetting(storage: Pick<Storage, 'getItem'> | null): boolean {
  try { return storage?.getItem(permissionCheckStorageKey) !== 'off'; } catch { return true; }
}

export function writePermissionCheckSetting(storage: Pick<Storage, 'setItem'> | null, on: boolean) {
  try { storage?.setItem(permissionCheckStorageKey, on ? 'on' : 'off'); } catch { /* the toggle still works for this session */ }
}

// The update check is off unless the user turns it on: the app contacts no one by itself. Pressing "Check for
// updates" always works. The time of the last automatic check and the version the user already heard about are
// kept so a launch asks at most once a day and never repeats itself for the same release.
export const updateCheckStorageKey = 'open-stream-hub.update-check';
export const updateLastCheckStorageKey = 'open-stream-hub.update-last-check';
export const updateSeenStorageKey = 'open-stream-hub.update-seen';
export const dayMs = 24 * 60 * 60 * 1000;

export function readUpdateCheckSetting(storage: Pick<Storage, 'getItem'> | null): boolean {
  try { return storage?.getItem(updateCheckStorageKey) === 'on'; } catch { return false; }
}

export function writeUpdateCheckSetting(storage: Pick<Storage, 'setItem'> | null, on: boolean) {
  try { storage?.setItem(updateCheckStorageKey, on ? 'on' : 'off'); } catch { /* the toggle still works for this session */ }
}

export function updateCheckDue(storage: Pick<Storage, 'getItem'> | null, now = Date.now()): boolean {
  try {
    const last = Number(storage?.getItem(updateLastCheckStorageKey));
    return !Number.isFinite(last) || last <= 0 || now - last >= dayMs || now < last;
  } catch { return true; }
}

export function markUpdateChecked(storage: Pick<Storage, 'setItem'> | null, now = Date.now()) {
  try { storage?.setItem(updateLastCheckStorageKey, String(now)); } catch { /* the next launch checks again */ }
}

export function updateAlreadySeen(storage: Pick<Storage, 'getItem'> | null, version: string): boolean {
  try { return storage?.getItem(updateSeenStorageKey) === version; } catch { return false; }
}

export function markUpdateSeen(storage: Pick<Storage, 'setItem'> | null, version: string) {
  try { storage?.setItem(updateSeenStorageKey, version); } catch { /* it may be shown once more */ }
}

// When a version was saved, for the "Earlier versions" list: a clock time
// today, otherwise the date and the clock time.
export function versionTimeLabel(modifiedAtMs: number, now = Date.now()): string {
  const time = (date: Date) => `${date.getHours()}:${String(date.getMinutes()).padStart(2, '0')}`;
  const saved = new Date(modifiedAtMs);
  const current = new Date(now);
  if (saved.toDateString() === current.toDateString()) return time(saved);
  const day = saved.getDate();
  const month = saved.toLocaleString('en', { month: 'short' });
  return `${day} ${month}, ${time(saved)}`;
}

// What a kept earlier version holds, against the open profile: its binding count with the difference, and its name when that
// differs ("12 bindings (2 more than now)", "Everyday · 9 bindings (same as now)"). A file that cannot be read says so.
export function versionSummary(version: { name: string | null; binding_count: number | null }, current: { name: string; bindingCount: number }): string {
  if (version.binding_count === null) return 'Cannot be read as a profile';
  const count = version.binding_count;
  const plural = (value: number) => `${value} ${value === 1 ? 'binding' : 'bindings'}`;
  const gap = count - current.bindingCount;
  const against = gap === 0 ? 'same as now' : `${Math.abs(gap)} ${gap > 0 ? 'more' : 'fewer'} than now`;
  const named = version.name !== null && version.name !== current.name ? `“${version.name}” · ` : '';
  return `${named}${plural(count)} (${against})`;
}

export const modules: { id: ModuleId; name: string; shortName: string; art: string; supported: boolean; input: string }[] = [
  { id: 'm131e', name: 'Encoder with IPS Display', shortName: 'Encoder IPS display', art: 'encoder', supported: true, input: 'Rotate · Press · Release' },
  { id: 'm4315', name: '15x Key IPS Display', shortName: '15-key IPS display', art: 'keys', supported: true, input: 'Press · Release' },
  { id: 'm003k', name: '3x Knob', shortName: '3-knob module', art: 'knob', supported: true, input: 'Rotate · Press · Release' },
  { id: 'm005s', name: '5x Fader Precision', shortName: '5-fader precision module', art: 'faders', supported: true, input: 'Position · 0–100' },
  { id: 'm032le', name: '2x Roller Scroll', shortName: '2-roller scroll module', art: 'rollers', supported: true, input: 'Up · Down' },
];

export const gestureLabels: Record<Gesture, string> = {
  clockwise: english('labels.gesture.clockwise'), counter_clockwise: english('labels.gesture.counterClockwise'),
  pressed: english('labels.gesture.pressed'), released: english('labels.gesture.released'), right: english('labels.gesture.right'), left: english('labels.gesture.left'),
  short_press: english('labels.gesture.shortPress'), long_press: english('labels.gesture.longPress'),
  position_changed: english('labels.gesture.positionChanged'), up: english('labels.gesture.up'), down: english('labels.gesture.down'),
};

export const gestures: Record<ServiceModule, Gesture[]> = {
  m003k: ['clockwise', 'counter_clockwise', 'pressed', 'released'],
  m131e: ['right', 'left', 'pressed', 'released', 'short_press', 'long_press'],
  m4315: ['pressed', 'released'],
  m005s: ['position_changed'],
  m032le: ['up', 'down'],
};

export const controlCounts: Record<ServiceModule, number> = { m003k: 3, m131e: 1, m4315: 15, m005s: 5, m032le: 2 };
export const faderMaximum = 100;
export const replayLabels: Record<ReplayKind, string> = {
  knobs: english('labels.replay.knobs'), dial: english('labels.replay.dial'), keys: english('labels.replay.keys'),
  faders: english('labels.replay.faders'), rollers: english('labels.replay.rollers'),
};

export function moduleNote(module: ServiceModule) {
  switch (module) {
    case 'm003k': return 'Knob order verified on hardware: with the single knob on top, Knob 3 is on top, Knob 1 bottom-left and Knob 2 bottom-right.';
    case 'm4315': return 'Key order verified on hardware: 5 columns by 3 rows, numbered row by row from the top left.';
    case 'm005s': return 'Fader input verified on hardware: all five faders report 0 at the bottom to 100 at the top, in order from fader 1.';
    case 'm131e': return 'Rotation verified on hardware: Right is clockwise and Left is counter-clockwise.';
    case 'm032le': return 'Roller input verified on hardware (the app sends the one request the module needs to report on macOS): Roller 1 is the right roller and Roller 2 the left one, and Up is away from you.';
  }
}

export function controlLabel(module: ServiceModule, control: number) {
  switch (module) {
    case 'm003k': return `Knob ${control + 1}`;
    case 'm131e': return 'Encoder';
    case 'm4315': return `Key ${control + 1}`;
    case 'm005s': return `Fader ${control + 1}`;
    case 'm032le': return `Roller ${control + 1}`;
  }
}

// 'Volume → Brightness (2/3)': index is the zero-based new current function.
export function dialSwitchLabel(change: DialFunctionSwitch): string {
  return `${change.from_function} → ${change.to_function} (${change.index + 1}/${change.count})`;
}

// By code points (never splits an emoji). The diagnostics scrub removes this same 24-character prefix (OBS_LABEL_PREFIX_CHARS).
const clipLabel = (name: string) => { const characters = Array.from(name); return characters.length > 24 ? `${characters.slice(0, 24).join('')}…` : name; };

export function actionLabel(action: Action | BindingAction | null): string {
  if (!action) return 'Unbound';
  switch (action.type) {
    case 'volume': return `Output volume ${action.delta > 0 ? '+' : ''}${action.delta} points`;
    case 'toggle_mute': return 'Toggle output mute';
    case 'shortcut': return `${action.modifiers.map(m => m[0].toUpperCase() + m.slice(1)).join(' + ')}${action.modifiers.length ? ' + ' : ''}${keyLabel(action.key)}`;
    case 'launch_app': return `Open ${appDisplayName(action.bundle_id)}`;
    case 'volume_from_position': return 'Follow fader position for output volume';
    case 'mic_input_volume_from_position': return 'Follow fader position for microphone volume';
    case 'obs_input_volume_from_position': return `Follow fader position for OBS input “${clipLabel(action.input)}”`;
    case 'obs_input_mute': return `OBS input “${clipLabel(action.input)}”: ${obsMuteOpLabels[action.op] ?? action.op}`;
    case 'obs_adjust_input_volume': return `OBS input “${clipLabel(action.input)}” ${action.step_db > 0 ? '+' : ''}${action.step_db} dB`;
    case 'obs_media_source': return `OBS media “${clipLabel(action.input)}”: ${obsMediaOpLabels[action.op] ?? action.op}`;
    case 'obs_set_input_volume': return `Set OBS input “${clipLabel(action.input)}” to ${action.percent}%`;
    case 'set_volume': return `Set output volume to ${action.percent}%`;
    case 'open_url': return `Open ${action.url}`;
    case 'media': return mediaLabels[action.command];
    case 'system': return systemLabels[action.command];
    case 'text': {
      const flat = action.text.replace(/\s+/g, ' ').trim();
      return `Paste “${flat.length > 24 ? `${flat.slice(0, 24)}…` : flat}”${action.press_enter ? ' + Return' : ''}`;
    }
    case 'set_variable': return `Set ${action.name || 'a variable'} to ${typeof action.value === 'string' ? `“${action.value}”` : typeof action.value === 'boolean' ? (action.value ? 'on' : 'off') : action.value}`;
    case 'toggle_variable': return `Flip ${action.name || 'a variable'}`;
    case 'add_to_variable': return `${action.name || 'A variable'} ${action.amount > 0 ? '+' : ''}${action.amount}`;
    case 'conditional': return `If ${conditionLabel(action.when)}: ${action.then.map(step => actionLabel(step)).join(', then ')}${action.else?.length ? `; otherwise ${action.else.map(step => actionLabel(step)).join(', then ')}` : ''}`;
    case 'multi_action': return `${action.actions.length} actions: ${action.actions.map(step => actionLabel(step)).join(', then ')}`;
    // The keys themselves are not listed here (they read like typed text); the inspector's macro
    // editor shows them, and the Execute confirmation discloses them.
    case 'macro': return `Macro: ${action.steps.length} keystroke${action.steps.length === 1 ? '' : 's'}, ${macroDurationLabel(macroDurationMs(action.steps))} planned`;
    case 'profile': return profileDirectionLabels[action.direction] ?? 'Switch profile';
    case 'timer': return `Timer ${timerDuration(action.seconds)}${action.label ? ` “${action.label}”` : ''}`;
    case 'terminal_command': return `Run “${clipLabel(action.command)}” in ${terminalAppLabels[action.app] ?? action.app}`;
    case 'run_program': return `Run ${clipLabel(action.program.split('/').pop() || action.program)}${action.args?.length ? ` with ${action.args.length} argument${action.args.length === 1 ? '' : 's'}` : ''}`;
    case 'plugin': return `${clipLabel(action.plugin.split('.').pop() || action.plugin)}: ${clipLabel(action.action)}`;
    case 'obs_virtual_camera': return `OBS virtual camera: ${obsOutputOpLabels[action.op] ?? action.op}`;
    case 'obs_stream': return `OBS stream: ${obsOutputOpLabels[action.op] ?? action.op}${action.confirm === 'press_twice' ? ' (press twice)' : ''}`;
    case 'obs_record': return `OBS recording: ${obsRecordOpLabels[action.op] ?? action.op}`;
    case 'obs_replay_buffer': return `OBS replay buffer: ${obsReplayBufferOpLabels[action.op] ?? action.op}`;
    case 'obs_studio_mode': return `OBS studio mode: ${obsSwitchOpLabels[action.op] ?? action.op}`;
    case 'obs_transition': return 'OBS studio transition';
    case 'obs_screenshot': return 'OBS screenshot';
    case 'obs_filter': return `OBS filter “${clipLabel(action.filter)}”: ${obsSwitchOpLabels[action.op] ?? action.op}`;
    case 'obs_source_visibility': return `OBS source “${clipLabel(action.source)}”: ${obsSwitchOpLabels[action.op] ?? action.op}`;
    case 'obs_scene_collection': return `OBS scene collection “${clipLabel(action.name)}”`;
    case 'obs_profile': return `OBS profile “${clipLabel(action.name)}”`;
    case 'obs_scene': return `OBS scene “${clipLabel(action.scene)}”`;
    case 'streamlabs_record': return 'Streamlabs recording: Toggle';
    case 'streamlabs_stream': return `Streamlabs stream: Toggle${action.confirm === 'press_twice' ? ' (press twice)' : ''}`;
    case 'streamlabs_studio_mode': return 'Streamlabs studio mode: Toggle';
    case 'streamlabs_transition': return 'Streamlabs studio transition';
    case 'streamlabs_scene': return `Streamlabs scene “${clipLabel(action.scene)}”${action.collection ? ` in “${clipLabel(action.collection)}”` : ''}`;
    case 'streamlabs_source_visibility': return `Streamlabs source “${clipLabel(action.source)}”: ${streamlabsVisibilityOpLabels[action.op] ?? action.op}`;
    case 'streamlabs_audio': return `Streamlabs audio “${clipLabel(action.source)}”: ${streamlabsAudioOpLabel(action.op)}`;
    case 'twitch_chat_message': return `Twitch chat message (${Array.from(action.message).length} characters)`;
    case 'twitch_clear_chat': return 'Twitch clear chat';
    case 'twitch_emote_mode': case 'twitch_subscriber_mode': case 'twitch_shield_mode':
      return `Twitch ${action.type === 'twitch_emote_mode' ? 'emote-only' : action.type === 'twitch_subscriber_mode' ? 'subscriber-only' : 'shield'} mode: ${twitchModeOpLabels[action.op] ?? action.op}`;
    case 'twitch_followers_mode': return `Twitch followers-only mode: ${twitchModeOpLabels[action.op] ?? action.op} (${action.duration_minutes} min)`;
    case 'twitch_slow_mode': return `Twitch slow mode: ${twitchModeOpLabels[action.op] ?? action.op} (${action.duration_seconds} s)`;
    case 'twitch_play_ad': return `Twitch play ad (${action.length_seconds} s)`;
    case 'twitch_set_stream_info': return `Twitch stream title “${clipLabel(action.title)}”${action.category ? ` in “${clipLabel(action.category)}”` : ''}`;
    case 'twitch_create_stream_marker': return `Twitch stream marker${action.description ? ` “${clipLabel(action.description)}”` : ''}`;
    case 'twitch_create_clip': return 'Twitch create clip';
    case 'twitch_open_last_clip': return 'Twitch open last clip';
  }
}

export interface BindingSelection { module: ServiceModule; control: number; gesture: Gesture; serial: string }

export function sameSelector(binding: Binding, selection: BindingSelection) {
  return binding.module === selection.module && binding.control === selection.control &&
    binding.gesture === selection.gesture && (binding.serial_number ?? '') === selection.serial;
}

// This edits the exact selector in a draft. Matching precedence and validation stay in Rust.
export function editBinding(profile: Profile, selection: BindingSelection, action: BindingAction | null): Profile {
  const index = profile.bindings.findIndex(binding => sameSelector(binding, selection));
  const bindings = [...profile.bindings];
  if (!action) {
    if (index !== -1) bindings.splice(index, 1);
  } else {
    const binding: Binding = {
      module: selection.module, control: selection.control, gesture: selection.gesture,
      ...(selection.serial ? { serial_number: selection.serial } : {}), action,
    };
    if (index === -1) bindings.push(binding); else bindings[index] = binding;
  }
  return { ...profile, bindings };
}

export const browserProfile: Profile = {
  schema_version: 1, name: 'Everyday', bindings: [
    { module: 'm003k', control: 0, gesture: 'clockwise', action: { type: 'volume', delta: 5 } },
    { module: 'm003k', control: 0, gesture: 'counter_clockwise', action: { type: 'volume', delta: -5 } },
    { module: 'm003k', control: 0, gesture: 'pressed', action: { type: 'toggle_mute' } },
    { module: 'm131e', control: 0, gesture: 'right', action: { type: 'volume', delta: 5 } },
  ],
};

export function errorMessage(error: unknown) {
  return error instanceof Error ? error.message : String(error);
}
