import type { BindingAction, MacroStep, Profile, StepAction } from './contracts';
import { conditionPluginUses, keyLabel, macroDurationLabel, macroDurationMs, maxRunProgramArgs, maxRunProgramArgsBytes, mediaLabels, multiActionSteps, pluginReferences, programReferences, systemLabels, urlOrigin } from './action-model';
import type { PluginUse } from './action-model';

// What a profile can really do on this Mac once Execute runs it. Built for the Execute confirmation, which must
// disclose every capability: the whole profile is walked (flat bindings, every keypad page and tile, dial functions
// and multi_action steps), not only what the editor shows now.

export type ActionKind = BindingAction['type'];
export type RiskLevel = 'normal' | 'elevated' | 'high';
export interface TextSnippet { text: string; chars: number; pressEnter: boolean; hasNewline: boolean }
export interface ProfileCapabilities {
  // Every action, multi_action steps included (a multi_action counts once itself and once per step).
  counts: Partial<Record<ActionKind, number>>;
  // Distinct snippets (same text and Return setting listed once), in profile order.
  texts: TextSnippet[];
  textPressesEnter: boolean;
  textHasNewline: boolean;
  // Distinct scheme://host[:port] of every open_url, never a path or query.
  urlOrigins: string[];
  // Distinct bundle ids of every launch_app.
  apps: string[];
  // Every distinct terminal_command, one plain-language entry each with the command line made visible, in profile order.
  // Each opens a terminal window and runs a line in the user's shell, so any raises the risk to high.
  terminalCommands: string[];
  // Every distinct run_program, one entry each with the path, every argument and the folder made visible, in profile
  // order. Each runs a program as you, so any raises the risk to high.
  programs: string[];
  // Every distinct plugin action, one entry each with the plugin, the action and every parameter made visible, in
  // profile order. A plugin is a program that runs as you, so any raises the risk to high.
  plugins: string[];
  // Every distinct plugin condition an if / else tests, named the same way as a check. The plugin is asked when the
  // if / else runs, so any raises the risk to high too.
  pluginChecks: string[];
  screenshot: boolean;
  // Undo or redo is sent to the focused app.
  undoRedo: boolean;
  // A shortcut that submits a line in a terminal (see submitKey) is bound somewhere.
  submitKey: boolean;
  launchApp: boolean;
  shortcut: boolean;
  multiAction: boolean;
  // A key sets, toggles or adds to agent_decision, the variable `osh agent ask` passes to an AI agent as the answer
  // to its permission prompt. It allows what the agent asked to do, so it raises the risk to high.
  answersAgentPrompts: boolean;
  // A profile key (next/previous saved profile) is bound somewhere. It switches profiles in the app only.
  switchesProfile: boolean;
  // A timer is bound somewhere: at its end the service shows a notification and plays a fixed system sound. Low risk,
  // so it never raises the level, but Execute discloses it.
  timers: boolean;
  // A play/pause, next or previous media key is bound somewhere: it reaches whichever app controls playback. Low risk.
  mediaKeys: boolean;
  // A media stop is bound somewhere: it stops Music or pauses Spotify when already running and does not start one that is
  // not running (macOS may relaunch one that quits at that very instant, without playing). Low risk.
  mediaStop: boolean;
  // Distinct OBS scene names of every obs_scene, in profile order. Each switches the OBS program scene over the
  // loopback OBS WebSocket configured in Settings.
  obsScenes: string[];
  // Distinct virtual camera / replay buffer operations (for example "toggle"), in profile order. Closed words, no user text.
  obsOutputs: string[];
  // OBS filters and source visibility changes, one plain-language entry each (names shown clipped), in profile order.
  obsItems: string[];
  // OBS scene collection and profile switches, one plain-language entry each (names shown clipped). OBS reloads, which
  // can interrupt a live output. Raises the risk to elevated.
  obsReloads: string[];
  // Streamlabs Desktop actions, one plain-language entry each (names shown clipped), in profile order. Going live,
  // recording and loading another scene collection raise the risk to elevated, like their OBS counterparts.
  streamlabs: string[];
  // Twitch actions for the signed-in user's own channel, one plain-language entry each (text shown clipped), in
  // profile order. They reach api.twitch.tv and id.twitch.tv over the internet. Playing an ad and changing the
  // stream title/category are audience-facing and raise the risk to elevated, like going live on OBS.
  twitch: string[];
  // The steps of every distinct multi_action, in profile order.
  sequences: StepAction[][];
  // The steps of every distinct macro, in profile order.
  macros: MacroStep[][];
  risk: RiskLevel;
  // Why risk is 'high', in plain language. Empty otherwise.
  riskReasons: string[];
}

// The variable a deck key sets to answer an agent's permission prompt (osh::AGENT_DECISION).
const agentDecision = 'agent_decision';
const isRecord = (value: unknown): value is Record<string, unknown> => typeof value === 'object' && value !== null && !Array.isArray(value);
const list = (value: unknown): unknown[] => Array.isArray(value) ? value : [];
const codePoints = (text: string) => Array.from(text).length;
const clipped = (text: string, max: number) => visibleText(Array.from(text).slice(0, max).join(''));
// \n is the only line break the service accepts; \r and the Unicode separators are rejected but still counted here.
const hasLineBreak = (text: string) => /[\n\r\u2028\u2029]/.test(text);

// Every action of the profile, top level only (multi_action steps are walked by profileCapabilities).
// Tolerates partial shapes, so a profile parsed from a run snapshot can be inspected too.
function profileActions(profile: Profile): unknown[] {
  const actions: unknown[] = [];
  for (const binding of list(profile.bindings)) if (isRecord(binding)) actions.push(binding.action);
  for (const page of list(isRecord(profile.keypad) ? profile.keypad.pages : undefined)) {
    for (const slot of list(isRecord(page) ? page.slots : undefined)) {
      if (isRecord(slot) && slot.type === 'action') for (const binding of list(slot.bindings)) if (isRecord(binding)) actions.push(binding.action);
    }
  }
  for (const dialFunction of list(profile.dial_functions)) {
    for (const binding of list(isRecord(dialFunction) ? dialFunction.bindings : undefined)) if (isRecord(binding)) actions.push(binding.action);
  }
  return actions;
}

// A shortcut that submits the current line in a terminal: Return (or Enter), and Control+M (CR), Control+J (LF) and
// Control+O (accept-line-and-down-history), which pass the service validation as plain letters.
export function submitChord(key: string, modifiers: unknown): boolean {
  const lowered = String(key).toLowerCase();
  const hasControl = isRecord(modifiers) || Array.isArray(modifiers) ? list(modifiers).includes('control') : false;
  return lowered === 'return' || lowered === 'enter' || lowered === 'keypad_enter'
    || (['m', 'j', 'o'].includes(lowered) && hasControl);
}
export function submitKey(step: unknown): boolean {
  if (!isRecord(step) || step.type !== 'shortcut') return false;
  return submitChord(String(step.key), step.modifiers);
}
const isShortcut = (step: unknown) => isRecord(step) && step.type === 'shortcut';
const isScreenshot = (step: unknown) => isRecord(step) && step.type === 'system' && step.command === 'screenshot';
// True when a step matching `first` is followed (anywhere later) by a step matching `then`.
const followedBy = (steps: unknown[], first: (step: unknown) => boolean, then: (step: unknown) => boolean) =>
  steps.some((step, index) => first(step) && steps.slice(index + 1).some(then));

// Why a list of steps that run one after another is rated high: what one step sets up for the next.
function sequenceReasons(steps: unknown[]): string[] {
  const reasons: string[] = [];
  const has = (type: string) => steps.some(step => isRecord(step) && step.type === type);
  if ((has('launch_app') || has('open_url')) && (has('text') || has('shortcut'))) reasons.push('A multi-step sequence opens an app or web page and then types or sends shortcuts into it.');
  if (steps.some(isScreenshot) && has('open_url')) reasons.push('A multi-step sequence captures the screen and opens a web page.');
  // Fails closed: any key after pasted text can submit it (Return, Control+M, Control+J, Control+O, app bindings).
  if (followedBy(steps, step => isRecord(step) && step.type === 'text', isShortcut)) reasons.push('A multi-step sequence pastes text and then sends keys after it.');
  if (followedBy(steps, isScreenshot, isShortcut)) reasons.push('A multi-step sequence captures the screen and then sends keys, which can paste it into another app.');
  return reasons;
}

// Snippets and step text are shown in full. A profile the service would accept never reaches this limit; anything
// longer (an invalid or hand-edited profile) is cut for display and rated high, so a hidden tail is never trusted.
export const maxShownChars = 4096;
export const tooLongReason = 'A snippet is too long to show in full.';

// An OBS output op is a closed word; anything else (a hand-edited profile) is shown clipped and flagged by the service.
const quoted = (name: unknown) => `“${snippetPreview(String(name ?? '')).text}”`;
const obsItemLine = (action: Record<string, unknown>) => action.type === 'obs_filter'
  ? `OBS filter ${quoted(action.filter)} on ${quoted(action.source)}: ${opWord(action.op, 'obs_filter')}`
  : `OBS source ${quoted(action.source)} in scene ${quoted(action.scene)}: ${opWord(action.op, 'obs_source_visibility')}`;
const obsInputVolumeLine = (action: Record<string, unknown>) => {
  switch (action.type) {
    case 'obs_set_input_volume': return `OBS input ${quoted(action.input)}: set volume to ${String(action.percent)}%`;
    case 'obs_adjust_input_volume': return `OBS input ${quoted(action.input)}: change volume by ${String(action.step_db)} dB`;
    case 'obs_input_mute': return `OBS input ${quoted(action.input)}: ${opWord(action.op, 'obs_input_mute')}`;
    case 'obs_media_source': return `OBS media source ${quoted(action.input)}: ${opWord(action.op, 'obs_media_source')}`;
    default: return `OBS input ${quoted(action.input)}: volume follows the fader`;
  }
};
// A terminal_command as the confirmation names it: the app, the command line and the folder it starts in, all visible.
const terminalLine = (action: Record<string, unknown>) => {
  const app = action.app === 'terminal' ? 'Terminal' : action.app === 'iterm2' ? 'iTerm2' : `${clipped(String(action.app), 20)} (unrecognised)`;
  const folder = typeof action.directory === 'string' ? ` in ${quoted(action.directory)}` : '';
  return `${app}: ${quoted(action.command)}${folder}`;
};
// A run_program as the confirmation names it: the path, the arguments as a JSON list (each quote inside one is escaped,
// so two different lists never read the same) and the folder it starts in.
// The list is shown whole for every list the service accepts: at most maxRunProgramArgsBytes of argument text, each
// character at most two once escaped (control characters are refused), plus quotes and a comma per argument and the
// brackets. A longer list (a hand-edited profile) is cut with a visible mark and rated high (tooLongReason).
export const maxShownArgsChars = 2 * maxRunProgramArgsBytes + 3 * maxRunProgramArgs + 2;
const programArgsPreview = (action: Record<string, unknown>) => snippetPreview(JSON.stringify(list(action.args).map(arg => String(arg))), maxShownArgsChars);
// With variables on, the arguments are shown as written, {{name}} included, and the variables that feed them are named
// with what this profile itself makes them: the declared starting value and every key that writes one (capabilities.rs
// counts each as part of the program, so a new one needs a new confirmation). The current value is never shown, since
// it can change after confirming.
type Feeds = Map<string, { starts?: unknown; sets: Set<string>; adds: Set<string>; flips: boolean }>;
const shownValue = (value: unknown) => typeof value === 'string' ? quoted(value) : String(value);
const feedLine = (name: string, feeds: Feeds) => {
  const feed = feeds.get(name);
  const parts: string[] = [];
  if (feed && 'starts' in feed) parts.push(`starts at ${shownValue(feed.starts)}`);
  if (feed?.sets.size) parts.push(`keys set it to ${[...feed.sets].join(' or ')}`);
  if (feed?.adds.size) parts.push(`keys add ${[...feed.adds].join(' or ')} to it`);
  if (feed?.flips) parts.push('keys flip it');
  return parts.length ? `${clipped(name, 32)} ${parts.join(', ')}` : '';
};
const programVariablesNote = (action: Record<string, unknown>, feeds: Feeds) =>
  action.variables === true ? variablesNote(programReferences(action), feeds) : '';
const variablesNote = (references: { names: string[]; malformed: boolean }, feeds: Feeds) => {
  if (references.malformed) return ', with a malformed variable reference (the service refuses it)';
  const names = [...new Set(references.names)];
  if (!names.length) return ', with variables on but none used';
  const written = names.map(name => feedLine(name, feeds)).filter(Boolean);
  const one = names.length === 1;
  return `, filling in the current value${one ? '' : 's'} of ${names.map(name => clipped(name, 32)).join(', ')} when pressed (${written.map(line => `${line}; `).join('')}other programs on this Mac can change ${one ? 'it' : 'them'})`;
};
const programLine = (action: Record<string, unknown>, feeds: Feeds = new Map()) => {
  const args = list(action.args);
  const folder = typeof action.directory === 'string' ? ` in ${quoted(action.directory)}` : '';
  const preview = programArgsPreview(action);
  const shown = `${preview.text}${preview.more ? ` … (${preview.more} more characters not shown)` : ''}`;
  return `${quoted(action.program)}${args.length ? ` with arguments ${shown}` : ' with no arguments'}${folder}${programVariablesNote(action, feeds)}`;
};
// A plugin action as the confirmation names it: the plugin's id, the action and every parameter as JSON (so two
// different sets never read the same), and the variables that feed its text parameters.
// A plugin condition reads the same with "check" before its id, and after it the answer it holds for and the minimum
// version (both part of what a Live run's re-confirmation pauses on, so a changed one reads as a new line).
const pluginLine = (action: Record<string, unknown>, feeds: Feeds = new Map(), check = false) => {
  const params = isRecord(action.params) ? action.params : {};
  const shown = Object.keys(params).length ? ` with ${snippetPreview(JSON.stringify(params), maxShownArgsChars).text}` : '';
  const variables = list(action.variables).length ? variablesNote(pluginReferences(action), feeds) : '';
  const answer = check ? ` (${action.value === false ? 'does not hold' : 'holds'}; needs ${clipped(String(action.min_version), 32)} or later)` : '';
  return `${clipped(String(action.plugin), 128)}: ${check ? 'check ' : ''}${clipped(String(check ? action.id : action.action), 64)}${answer}${shown}${variables}`;
};
const pluginCheckLine = (use: PluginUse, feeds: Feeds) => pluginLine(use as unknown as Record<string, unknown>, feeds, true);
// What the profile makes each variable a run_program fills in, read from every action and step (see programVariablesNote).
function programFeeds(profile: Profile): Feeds {
  const steps: Record<string, unknown>[] = [];
  const walk = (action: unknown, depth: number) => {
    if (!isRecord(action) || depth > 4) return;
    steps.push(action);
    for (const step of [...list(action.actions), ...list(action.then), ...list(action.else)]) walk(step, depth + 1);
  };
  for (const action of profileActions(profile)) walk(action, 0);
  const feeds: Feeds = new Map();
  for (const step of steps) {
    const names = step.type === 'run_program' ? programReferences(step).names : step.type === 'plugin' ? pluginReferences(step).names
      : step.type === 'conditional' ? conditionPluginUses(step.when).flatMap(use => pluginReferences(use).names) : [];
    for (const name of names) feeds.set(name, { sets: new Set(), adds: new Set(), flips: false });
  }
  for (const variable of list(profile.variables)) {
    const feed = isRecord(variable) ? feeds.get(String(variable.name)) : undefined;
    if (feed && isRecord(variable)) feed.starts = variable.value;
  }
  for (const step of steps) {
    const feed = feeds.get(String(step.name));
    if (!feed) continue;
    if (step.type === 'set_variable') feed.sets.add(shownValue(step.value));
    else if (step.type === 'add_to_variable') feed.adds.add(String(step.amount));
    else if (step.type === 'toggle_variable') feed.flips = true;
  }
  return feeds;
}
const obsReloadLine = (action: Record<string, unknown>) =>
  `OBS ${action.type === 'obs_profile' ? 'profile' : 'scene collection'} ${quoted(action.name)}`;
const outputOps = ['toggle', 'start', 'stop'];
const obsOpSets: Record<string, string[]> = {
  obs_virtual_camera: outputOps, obs_replay_buffer: [...outputOps, 'save'],
  obs_input_mute: ['toggle', 'mute', 'unmute'], obs_media_source: ['play_pause', 'play_stop', 'play_restart', 'stop'],
  obs_stream: outputOps, obs_record: [...outputOps, 'pause', 'resume', 'toggle_pause'],
  obs_studio_mode: ['toggle', 'on', 'off'], obs_filter: ['toggle', 'on', 'off'], obs_source_visibility: ['toggle', 'on', 'off'],
  twitch_emote_mode: ['toggle', 'on', 'off'], twitch_followers_mode: ['toggle', 'on', 'off'], twitch_slow_mode: ['toggle', 'on', 'off'],
  twitch_subscriber_mode: ['toggle', 'on', 'off'], twitch_shield_mode: ['toggle', 'on', 'off'],
};
const opWord = (op: unknown, type: string) => typeof op === 'string' && obsOpSets[type]?.includes(op) ? op : `${clipped(String(op), 20)} (unrecognised)`;
// A Streamlabs audio op is a one-key object; anything else (a hand-edited profile) is shown clipped and flagged.
const streamlabsAudioWord = (op: unknown) => {
  const value = isRecord(op) && Object.keys(op).length === 1 ? op : null;
  if (value && Number.isInteger(value.set)) return `set the level to ${String(value.set)}%`;
  if (value && Number.isInteger(value.adjust)) return `change the level by ${String(value.adjust)}%`;
  if (value && typeof value.mute === 'string' && ['toggle', 'mute', 'unmute'].includes(value.mute)) return value.mute === 'toggle' ? 'toggle mute' : value.mute;
  return `${clipped(JSON.stringify(op) ?? String(op), 20)} (unrecognised)`;
};
const streamlabsLine = (action: Record<string, unknown>): string => {
  switch (action.type) {
    case 'streamlabs_record': return 'Streamlabs recording: toggle';
    case 'streamlabs_stream': return `Streamlabs stream: toggle${action.confirm === 'press_twice' ? ' (press twice)' : ''}`;
    case 'streamlabs_studio_mode': return 'Streamlabs studio mode: toggle';
    case 'streamlabs_transition': return 'Streamlabs studio transition';
    case 'streamlabs_scene': return `Streamlabs scene ${quoted(action.scene)}${typeof action.collection === 'string' ? ` in scene collection ${quoted(action.collection)} (loaded first when not active)` : ''}`;
    case 'streamlabs_source_visibility': {
      const op = typeof action.op === 'string' && ['toggle', 'show', 'hide'].includes(action.op) ? action.op : `${clipped(String(action.op), 20)} (unrecognised)`;
      return `Streamlabs source ${quoted(action.source)} in scene ${quoted(action.scene)}: ${op}`;
    }
    default: return `Streamlabs audio source ${quoted(action.source)}: ${streamlabsAudioWord(action.op)}`;
  }
};
// The twitch_* actions: text fields are shown clipped (and made visible) like snippets; the op is a closed word; the
// durations are numbers. Playing an ad and setting the stream info are audience-facing (handled in profileCapabilities).
const twitchLine = (action: Record<string, unknown>): string => {
  switch (action.type) {
    case 'twitch_chat_message': return `Twitch chat message ${quoted(action.message)} on your own channel`;
    case 'twitch_clear_chat': return 'Twitch clear chat: delete every chat message on your own channel';
    case 'twitch_emote_mode': return `Twitch emote-only chat: ${opWord(action.op, 'twitch_emote_mode')}`;
    case 'twitch_followers_mode': return `Twitch followers-only chat: ${opWord(action.op, 'twitch_followers_mode')}${Number.isInteger(action.duration_minutes) ? ` (minimum follow ${String(action.duration_minutes)} min)` : ''}`;
    case 'twitch_slow_mode': return `Twitch slow mode: ${opWord(action.op, 'twitch_slow_mode')}${Number.isInteger(action.duration_seconds) ? ` (${String(action.duration_seconds)} s between messages)` : ''}`;
    case 'twitch_subscriber_mode': return `Twitch subscriber-only chat: ${opWord(action.op, 'twitch_subscriber_mode')}`;
    case 'twitch_shield_mode': return `Twitch shield mode: ${opWord(action.op, 'twitch_shield_mode')}`;
    case 'twitch_play_ad': return `Twitch play a ${[30, 60, 90, 120, 150, 180].includes(Number(action.length_seconds)) ? String(action.length_seconds) : `${clipped(String(action.length_seconds), 20)} (unrecognised)`}-second commercial on your channel (it must be live)`;
    case 'twitch_set_stream_info': return `Twitch set the stream title to ${quoted(action.title)}${typeof action.category === 'string' ? ` and the category to ${quoted(action.category)} (resolved by name at run time)` : ''} on your channel`;
    case 'twitch_create_stream_marker': return `Twitch create a stream marker${typeof action.description === 'string' ? ` ${quoted(action.description)}` : ''} on your channel (it must be live)`;
    case 'twitch_create_clip': return 'Twitch create a clip of your channel (it must be live)';
    default: return 'Twitch open the last created clip of this run in the browser';
  }
};

export function profileCapabilities(profile: Profile): ProfileCapabilities {
  const counts: Partial<Record<ActionKind, number>> = {};
  const texts = new Map<string, TextSnippet>();
  const origins = new Set<string>();
  const apps = new Set<string>();
  const terminalCommands = new Set<string>();
  // Keyed by the exact action, as capabilities.rs identifies it, so two programs never merge into one entry.
  const programs = new Map<string, string>();
  const plugins = new Map<string, string>();
  const pluginChecks = new Map<string, string>();
  const feeds = programFeeds(profile);
  const obsScenes = new Set<string>();
  const obsOutputs = new Set<string>();
  const obsItems = new Set<string>();
  const obsReloads = new Set<string>();
  const streamlabs = new Set<string>();
  const twitch = new Set<string>();
  let liveOutput = false;
  const sequences = new Map<string, StepAction[]>();
  const macros = new Map<string, MacroStep[]>();
  const reasons = new Set<string>();
  let screenshot = false;
  let undoRedo = false;
  let submits = false;
  let mediaKeys = false;
  let mediaStop = false;
  let answersAgentPrompts = false;

  const visit = (action: unknown, depth: number) => {
    if (!isRecord(action)) return;
    if (typeof action.type !== 'string') { reasons.add('An action without a type cannot be checked.'); return; }
    const kind = action.type as ActionKind;
    counts[kind] = (counts[kind] ?? 0) + 1;
    switch (kind) {
      // profile only asks the session manager for another saved profile; nothing runs on the host.
      // timer shows a notification and plays a fixed system sound; its label is plain notification text.
      case 'volume': case 'set_volume': case 'toggle_mute': case 'volume_from_position': case 'mic_input_volume_from_position': case 'profile': case 'timer': break;
      // A variable is the profile's own memory, with one exception: agent_decision answers an AI agent's permission
      // prompt through `osh agent ask` (capabilities.rs and import_flags::needs_review treat it the same way).
      case 'set_variable': case 'toggle_variable': case 'add_to_variable':
        if (action.name === agentDecision) {
          answersAgentPrompts = true;
          reasons.add('A key answers AI agent permission prompts: it can allow what Claude Code or Codex asks to do.');
        }
        break;
      // A media key or a stop of an already running player: disclosed, but low risk.
      case 'media': if (action.command === 'stop') mediaStop = true; else mediaKeys = true; break;
      case 'shortcut': if (submitKey(action)) submits = true; break;
      case 'text': {
        const text = typeof action.text === 'string' ? action.text : '';
        const snippet = { text, chars: codePoints(text), pressEnter: action.press_enter === true, hasNewline: hasLineBreak(text) };
        texts.set(JSON.stringify([text, snippet.pressEnter]), snippet);
        if (snippet.pressEnter) reasons.add('A text snippet presses Return after pasting.');
        if (snippet.hasNewline) reasons.add('A text snippet contains line breaks.');
        if (snippet.chars > maxShownChars) reasons.add(tooLongReason);
        break;
      }
      case 'open_url':
        origins.add(urlOrigin(String(action.url)));
        if (codePoints(String(action.url)) > maxShownChars) reasons.add(tooLongReason);
        break;
      case 'launch_app': apps.add(String(action.bundle_id)); break;
      case 'terminal_command':
        terminalCommands.add(terminalLine(action));
        reasons.add('A key opens a terminal window and runs a command line in your shell.');
        for (const field of [action.command, action.directory]) if (codePoints(String(field ?? '')) > maxShownChars) reasons.add(tooLongReason);
        break;
      case 'run_program':
        programs.set(JSON.stringify([action.program, list(action.args), action.directory ?? null, action.variables === true]), programLine(action, feeds));
        reasons.add('A key runs a program on this Mac as you.');
        for (const field of [action.program, action.directory, ...list(action.args)]) if (codePoints(String(field ?? '')) > maxShownChars) reasons.add(tooLongReason);
        if (programArgsPreview(action).more) reasons.add(tooLongReason);
        break;
      // Keyed like capabilities.rs (the minimum version changes which plugin answers, not what is asked).
      case 'plugin':
        plugins.set(JSON.stringify([action.plugin, action.action, action.params ?? {}, list(action.variables)]), pluginLine(action, feeds));
        reasons.add('A key asks a plugin to act. A plugin is a program on this Mac that runs as you.');
        if (JSON.stringify(action.params ?? {}).length > maxShownArgsChars) reasons.add(tooLongReason);
        break;
      // A host effect (a request to OBS on this Mac) that only changes the visible scene: shown, but low risk.
      case 'obs_scene':
        obsScenes.add(String(action.scene));
        if (codePoints(String(action.scene)) > maxShownChars) reasons.add(tooLongReason);
        break;
      // Local OBS outputs: neither publishes to an audience by itself, so they are shown but low risk.
      case 'obs_virtual_camera': obsOutputs.add(`virtual camera ${opWord(action.op, 'obs_virtual_camera')}`); break;
      case 'obs_replay_buffer': obsOutputs.add(`replay buffer ${opWord(action.op, 'obs_replay_buffer')}`); break;
      // Going live, ending a broadcast or a recording cannot be undone from the controller: elevated.
      case 'obs_stream': obsOutputs.add(`stream ${opWord(action.op, 'obs_stream')}${action.confirm === 'press_twice' ? ' (press twice)' : ''}`); liveOutput = true; break;
      case 'obs_record': obsOutputs.add(`recording ${opWord(action.op, 'obs_record')}`); liveOutput = true; break;
      case 'obs_studio_mode': obsOutputs.add(`studio mode ${opWord(action.op, 'obs_studio_mode')}`); break;
      case 'obs_transition': obsOutputs.add('studio transition'); break;
      // The one OBS action that writes a file (a PNG in Pictures): elevated.
      case 'obs_screenshot': obsOutputs.add('screenshot to Pictures'); liveOutput = true; break;
      // Names are user text: shown clipped, and a very long one is a reason to look closer.
      case 'obs_filter':
      case 'obs_source_visibility':
        obsItems.add(obsItemLine(action));
        for (const name of [action.scene, action.source, action.filter]) if (codePoints(String(name ?? '')) > maxShownChars) reasons.add(tooLongReason);
        break;
      // A fader (or a fixed level) driving an OBS input's volume: a local OBS effect, shown by input name.
      case 'obs_input_volume_from_position':
      case 'obs_input_mute':
      case 'obs_adjust_input_volume':
      case 'obs_media_source':
      case 'obs_set_input_volume':
        obsItems.add(obsInputVolumeLine(action));
        if (codePoints(String(action.input ?? '')) > maxShownChars) reasons.add(tooLongReason);
        break;
      case 'obs_scene_collection':
      case 'obs_profile':
        obsReloads.add(obsReloadLine(action));
        if (codePoints(String(action.name ?? '')) > maxShownChars) reasons.add(tooLongReason);
        break;
      // Streamlabs Desktop over its loopback Remote Control API. Going live, recording and loading another scene
      // collection (which can interrupt a live output) are elevated, like obs_stream, obs_record and the OBS reloads.
      case 'streamlabs_record': case 'streamlabs_stream': case 'streamlabs_studio_mode': case 'streamlabs_transition':
      case 'streamlabs_scene': case 'streamlabs_source_visibility': case 'streamlabs_audio':
        streamlabs.add(streamlabsLine(action));
        if (kind === 'streamlabs_record' || kind === 'streamlabs_stream' || (kind === 'streamlabs_scene' && typeof action.collection === 'string')) liveOutput = true;
        for (const name of [action.scene, action.source, action.collection]) if (codePoints(String(name ?? '')) > maxShownChars) reasons.add(tooLongReason);
        break;
      // Twitch Helix calls to api.twitch.tv / id.twitch.tv for the signed-in user's own channel. Playing an ad and
      // changing the stream title/category are visible to the audience, so they are elevated like going live.
      case 'twitch_chat_message': case 'twitch_clear_chat': case 'twitch_emote_mode': case 'twitch_followers_mode':
      case 'twitch_slow_mode': case 'twitch_subscriber_mode': case 'twitch_shield_mode': case 'twitch_play_ad':
      case 'twitch_set_stream_info': case 'twitch_create_stream_marker': case 'twitch_create_clip': case 'twitch_open_last_clip':
        twitch.add(twitchLine(action));
        if (kind === 'twitch_play_ad' || kind === 'twitch_set_stream_info') liveOutput = true;
        for (const text of [action.message, action.title, action.category, action.description]) if (codePoints(String(text ?? '')) > maxShownChars) reasons.add(tooLongReason);
        break;
      case 'system': if (action.command === 'screenshot') screenshot = true; else undoRedo = true; break;
      case 'conditional': {
        // A plugin condition asks the plugin when the if / else runs: named like a plugin action, and high risk.
        for (const use of conditionPluginUses(action.when)) {
          pluginChecks.set(JSON.stringify([use.plugin, use.min_version, use.id, use.value, use.params ?? {}, list(use.variables)]), pluginCheckLine(use, feeds));
          reasons.add('A key asks a plugin to check something before an if / else chooses what to do. A plugin is a program on this Mac that runs as you.');
          if (JSON.stringify(use.params ?? {}).length > maxShownArgsChars) reasons.add(tooLongReason);
        }
        // Both branches are walked and disclosed like multi-action steps, since either can run. Which one depends on
        // a state read at press time (OBS or the output), so the profile can do whatever either branch can.
        for (const steps of [list(action.then), list(action.else)]) {
          if (depth < 4) for (const step of steps) visit(step, depth + 1);
          if (steps.length > 0) sequences.set(JSON.stringify(steps), steps as StepAction[]);
          sequenceReasons(steps).forEach(reason => reasons.add(reason));
        }
        break;
      }
      case 'multi_action': {
        const steps = list(action.actions);
        // The service rejects nested sequences; they are still walked so nothing hides inside one.
        if (depth < 4) for (const step of steps) visit(step, depth + 1);
        sequences.set(JSON.stringify(steps), steps as StepAction[]);
        sequenceReasons(steps).forEach(reason => reasons.add(reason));
        break;
      }
      case 'macro': {
        // The recorded keys play one after another into the focused app, so a
        // macro that types bare characters can run commands in a terminal,
        // like a pasted snippet with line breaks can. A modifier chord
        // (Command+C) is a shortcut, not typing. The steps themselves are
        // disclosed below; the keys are shown, never trusted silently.
        const steps = list(action.steps).filter(isRecord) as unknown as MacroStep[];
        macros.set(JSON.stringify(steps), steps);
        const typesText = steps.some(step => list(step?.modifiers).length === 0 && /^[a-z0-9 ]$/i.test(String(step?.key)));
        const submits = steps.some(step => submitChord(String(step?.key), step?.modifiers));
        if (typesText) reasons.add('A macro types characters one by one; in a terminal they can run commands.');
        if (submits) reasons.add('A macro presses a key that submits a line (Return, Keypad Enter, Control+M, Control+J or Control+O).');
        break;
      }
      default: {
        // Adding an Action variant without handling it here fails the build.
        const unchecked: never = kind;
        reasons.add(`An action of an unrecognised type (${clipped(String(unchecked), 40)}) cannot be checked.`);
      }
    }
  };
  for (const action of profileActions(profile)) visit(action, 0);

  const snippets = [...texts.values()];
  const elevated = snippets.length > 0 || twitchMessages.size > 0 || origins.size > 0 || screenshot || obsReloads.size > 0 || liveOutput || macros.size > 0 || (counts.multi_action ?? 0) > 0 || (counts.conditional ?? 0) > 0;
  return {
    counts, texts: snippets,
    textPressesEnter: snippets.some(snippet => snippet.pressEnter), textHasNewline: snippets.some(snippet => snippet.hasNewline),
    urlOrigins: [...origins], apps: [...apps], terminalCommands: [...terminalCommands], programs: [...programs.values()], plugins: [...plugins.values()], pluginChecks: [...pluginChecks.values()], screenshot, undoRedo, submitKey: submits,
    launchApp: (counts.launch_app ?? 0) > 0, shortcut: (counts.shortcut ?? 0) > 0, multiAction: (counts.multi_action ?? 0) > 0,
    switchesProfile: (counts.profile ?? 0) > 0,
    answersAgentPrompts,
    timers: (counts.timer ?? 0) > 0,
    mediaKeys, mediaStop,
    obsScenes: [...obsScenes],
    obsOutputs: [...obsOutputs],
    obsItems: [...obsItems],
    obsReloads: [...obsReloads],
    streamlabs: [...streamlabs],
    twitch: [...twitch],
    sequences: [...sequences.values()],
    macros: [...macros.values()],
    risk: reasons.size > 0 ? 'high' : elevated ? 'elevated' : 'normal',
    riskReasons: [...reasons],
  };
}

// Parses a run snapshot (stableStringify of the profile) back into a profile, or null when the run has none.
export function snapshotProfile(snapshot: string): Profile | null {
  if (!snapshot.startsWith('{')) return null;
  try {
    const parsed: unknown = JSON.parse(snapshot);
    return isRecord(parsed) && Array.isArray(parsed.bindings) ? parsed as unknown as Profile : null;
  } catch {
    return null;
  }
}

const hex = (code: number) => `\\u{${code.toString(16).toUpperCase()}}`;
const escapeAll = (text: string) => Array.from(text, character => hex(character.codePointAt(0)!)).join('');
// Characters that render as nothing or as a plain space but are not one. Variation selectors stay (emoji use them).
const hiddenCharacter = /[\p{Cc}\p{Cf}\p{Zl}\p{Zp}\p{Default_Ignorable_Code_Point}\u{2060}-\u{206F}]|(?! )\p{Zs}/u;
const variationSelector = /[\u{FE00}-\u{FE0F}\u{e0100}-\u{e01ef}]/u;
// More than 3 combining marks in a row (a "Zalgo" stack) can draw over neighbouring text, so such runs are escaped.
const markRun = /(\p{M}{4,})/u;

// The text with every invisible or control character made visible: ⏎ for a newline, ⇥ for a tab and \u{…} escapes
// for everything else that would not show (other control characters, format and bidi characters, zero-width and
// unusual spaces, line/paragraph separators) or could obscure other text (runs of more than 3 combining marks).
export function visibleText(text: string): string {
  // split with a capture group puts the mark runs at the odd indices.
  return text.split(markRun).map((part, index) => index % 2 ? escapeAll(part) : Array.from(part, character =>
    character === '\n' ? '⏎' : character === '\t' ? '⇥'
      : hiddenCharacter.test(character) && !variationSelector.test(character) ? hex(character.codePointAt(0)!) : character).join('')).join('');
}

// visibleText of the whole snippet, up to maxShownChars characters (code points); `more` counts any cut tail, which
// profileCapabilities rates high (tooLongReason).
export function snippetPreview(text: string, max = maxShownChars): { text: string; more: number } {
  const characters = Array.from(text);
  return { text: visibleText(characters.slice(0, max).join('')), more: Math.max(0, characters.length - max) };
}

const modifierLabel = (modifier: string) => modifier[0].toUpperCase() + modifier.slice(1);

// One multi_action step: its kind and key fields, with text made visible.
export function stepLabel(step: StepAction): string {
  switch (step.type) {
    case 'volume': return `Change output volume by ${step.delta > 0 ? '+' : ''}${step.delta}`;
    case 'set_volume': return `Set output volume to ${step.percent}%`;
    case 'toggle_mute': return 'Toggle output mute';
    case 'shortcut': return `Press ${[...list(step.modifiers).map(String).map(modifierLabel), keyLabel(String(step.key))].join(' + ')}`;
    case 'launch_app': return `Open application ${String(step.bundle_id)}`;
    case 'run_program': return `Run the program ${programLine(step)}`;
    case 'plugin': return `Ask the plugin ${pluginLine(step as unknown as Record<string, unknown>)}`;
    case 'open_url': {
      const preview = snippetPreview(String(step.url));
      return `Open web page ${preview.text}${preview.more ? `… (${preview.more} more characters not shown)` : ''}`;
    }
    case 'media': return step.command === 'stop' ? 'Stop Music or Spotify if running' : `Press the ${step.command === 'play_pause' ? 'Play/pause' : mediaLabels[step.command] ?? String(step.command)} media key`;
    case 'system': return step.command === 'screenshot' ? 'Capture the whole screen to the clipboard' : systemLabels[step.command] ?? String(step.command);
    case 'obs_scene': {
      const preview = snippetPreview(String(step.scene));
      return `Switch OBS to the scene “${preview.text}”${preview.more ? `… (${preview.more} more characters not shown)` : ''}`;
    }
    case 'obs_studio_mode': return `OBS studio mode: ${opWord(step.op, 'obs_studio_mode')}`;
    case 'obs_transition': return 'OBS studio transition';
    case 'obs_screenshot': return 'OBS screenshot: save a PNG of the program scene to Pictures';
    case 'obs_filter': case 'obs_source_visibility': return obsItemLine(step);
    case 'obs_set_input_volume': case 'obs_adjust_input_volume': case 'obs_input_mute': case 'obs_media_source': return obsInputVolumeLine(step);
    case 'obs_scene_collection': case 'obs_profile': return `Switch ${obsReloadLine(step)} (OBS reloads)`;
    case 'obs_virtual_camera': return `OBS virtual camera: ${opWord(step.op, 'obs_virtual_camera')}`;
    case 'obs_replay_buffer': return `OBS replay buffer: ${opWord(step.op, 'obs_replay_buffer')}`;
    case 'obs_stream': return `OBS stream: ${opWord(step.op, 'obs_stream')}${step.confirm === 'press_twice' ? ' (press twice)' : ''}`;
    case 'obs_record': return `OBS recording: ${opWord(step.op, 'obs_record')}`;
    case 'streamlabs_record': case 'streamlabs_stream': case 'streamlabs_studio_mode': case 'streamlabs_transition':
    case 'streamlabs_scene': case 'streamlabs_source_visibility': case 'streamlabs_audio': return streamlabsLine(step);
    case 'twitch_chat_message': case 'twitch_clear_chat': case 'twitch_emote_mode': case 'twitch_followers_mode':
    case 'twitch_slow_mode': case 'twitch_subscriber_mode': case 'twitch_shield_mode': case 'twitch_play_ad':
    case 'twitch_set_stream_info': case 'twitch_create_stream_marker': case 'twitch_create_clip': case 'twitch_open_last_clip':
      return twitchLine(step);
    case 'text': {
      const preview = snippetPreview(typeof step.text === 'string' ? step.text : '');
      return `Paste “${preview.text}”${preview.more ? `… (${preview.more} more characters not shown)` : ''}${step.press_enter ? ', then press Return' : ''}`;
    }
    default: return `Unrecognised step ${clipped(String((step as { type?: unknown }).type), 40)} (cannot be checked)`;
  }
}

const plural = (count: number, one: string, many = `${one}s`) => `${count} ${count === 1 ? one : many}`;
const sum = (counts: Partial<Record<ActionKind, number>>, kinds: ActionKind[]) => kinds.reduce((total, kind) => total + (counts[kind] ?? 0), 0);

// One macro step in the Execute disclosure: the chord, its wait and its hold.
export function macroStepLabel(step: MacroStep): string {
  const chord = [...step.modifiers.map(modifier => modifierLabel(String(modifier))), keyLabel(String(step.key))].join(' + ');
  const wait = step.delay_before_ms ? `, after ${step.delay_before_ms.toLocaleString('en-US')} ms` : '';
  const hold = step.hold_ms ? `, held ${step.hold_ms.toLocaleString('en-US')} ms` : '';
  return `Press ${chord}${wait}${hold}`;
}

// The whole of one macro in the Execute disclosure: its steps, with the total
// time its waits and holds plan to spend.
export function macroLabel(steps: MacroStep[]): string {
  return `${steps.length} keystroke${steps.length === 1 ? '' : 's'} over ${macroDurationLabel(macroDurationMs(steps))}`;
}

// The capabilities in plain language, most consequential first.
export function capabilityLines(capabilities: ProfileCapabilities): string[] {
  const { counts } = capabilities;
  const lines: string[] = [];
  if (capabilities.texts.length) lines.push(`Pastes ${plural(capabilities.texts.length, 'text snippet')} into the focused app (shown below).`);
  if (capabilities.textPressesEnter) lines.push('Presses Return after pasting. In a terminal this runs commands.');
  if (capabilities.textHasNewline) lines.push('Pastes text with line breaks. In a terminal each line can run as a command.');
  if (capabilities.urlOrigins.length) lines.push(`Opens web pages: ${capabilities.urlOrigins.join(', ')}.`);
  if (capabilities.screenshot) lines.push('Captures the whole screen to the clipboard.');
  if (capabilities.multiAction) lines.push(`Runs ${plural(capabilities.sequences.length, 'multi-step sequence')} (up to ${multiActionSteps.maximum} steps each, shown below).`);
  if (capabilities.macros.length) lines.push(`Replays ${plural(capabilities.macros.length, 'recorded macro')} of keystrokes with pauses between them (shown below).`);
  if (capabilities.terminalCommands.length) lines.push(`Opens a new terminal window and runs a command line in your shell, which can do anything you could type there: ${capabilities.terminalCommands.join('; ')}.`);
  if (capabilities.programs.length) lines.push(`Runs programs on this Mac as you, which can do anything you could do: ${capabilities.programs.join('; ')}.`);
  if (capabilities.plugins.length) lines.push(`Asks plugins to act. A plugin is a program on this Mac that runs as you and can do anything you could do; it starts while this profile is executed: ${capabilities.plugins.join('; ')}.`);
  if (capabilities.pluginChecks.length) lines.push(`Asks plugins to check something each time an if / else using one runs. A plugin is a program on this Mac that runs as you and can do anything you could do; it starts while this profile is executed: ${capabilities.pluginChecks.join('; ')}.`);
  if (capabilities.answersAgentPrompts) lines.push('Answers AI agent permission prompts: a key sets agent_decision, which osh agent ask passes to Claude Code or Codex as Allow or Deny.');
  if (capabilities.apps.length) lines.push(`Opens applications: ${capabilities.apps.join(', ')}.`);
  if (capabilities.shortcut) lines.push(`Sends ${plural(counts.shortcut ?? 0, 'keyboard shortcut')} to the focused app.`);
  if (capabilities.submitKey && capabilities.texts.length) lines.push('Has a key that submits a line (Return, Control+M, Control+J or Control+O). Pressed after pasted text, it runs commands in a terminal.');
  if (capabilities.undoRedo) lines.push('Sends Undo or Redo to the focused app.');
  if (capabilities.obsScenes.length) lines.push(`Switches OBS scenes through the OBS WebSocket on this Mac (when OBS is turned on in Settings): ${capabilities.obsScenes.map(scene => `“${snippetPreview(scene).text}”`).join(', ')}.`);
  if (capabilities.obsOutputs.length) lines.push(`Controls OBS outputs through the OBS WebSocket on this Mac (when OBS is turned on in Settings): ${capabilities.obsOutputs.join(', ')}.`);
  if (capabilities.obsItems.length) lines.push(`Changes OBS filters or source visibility through the OBS WebSocket on this Mac (when OBS is turned on in Settings): ${capabilities.obsItems.join('; ')}.`);
  if (capabilities.obsReloads.length) lines.push(`Switches the OBS scene collection or profile through the OBS WebSocket on this Mac (when OBS is turned on in Settings); OBS reloads and this can interrupt a live stream or recording: ${capabilities.obsReloads.join('; ')}.`);
  if (capabilities.twitchMessages.length) lines.push(`Sends Twitch chat messages to your own channel from your Twitch account (when Twitch is turned on and signed in in Settings). The text leaves this Mac and is public: ${capabilities.twitchMessages.map(message => `“${snippetPreview(message).text}”`).join(', ')}.`);
  if (capabilities.streamlabs.length) lines.push(`Controls Streamlabs Desktop through its Remote Control API on this Mac (when Streamlabs is turned on in Settings): ${capabilities.streamlabs.join('; ')}.`);
  if (capabilities.twitch.length) lines.push(`Sends requests to Twitch over the internet (api.twitch.tv and id.twitch.tv), for the channel you sign in to in Settings: ${capabilities.twitch.join('; ')}.`);
  if (sum(counts, ['volume', 'set_volume', 'toggle_mute', 'volume_from_position'])) lines.push('Changes the output volume or mute.');
  if (counts.mic_input_volume_from_position) lines.push('Sets the microphone input volume from a fader.');
  if (capabilities.mediaKeys) lines.push('Sends media keys (play/pause, next, previous) to whichever app controls playback. macOS may ask for Accessibility permission.');
  if (capabilities.mediaStop) lines.push('Stops Music or Spotify if running; it does not start a player that is not running (one that quits at that instant may be relaunched by macOS, without playing). macOS may ask for Automation permission to control them.');
  if (capabilities.timers) lines.push(`Runs countdown timers (${plural(counts.timer ?? 0, 'timer')} bound). When one ends, macOS shows a notification and plays a system sound. Pressing the same control again cancels it; stopping the run cancels them all.`);
  if (capabilities.switchesProfile) lines.push('Switches profile: a key moves this run to the next or previous saved profile. Actions then pause until you confirm the new profile.');
  if (!lines.length) lines.push('No actions are bound yet, so nothing will run until you add some.');
  return lines;
}
