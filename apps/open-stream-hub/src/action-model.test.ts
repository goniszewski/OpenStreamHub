import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import type { Action } from './contracts';
import {
  conditionLabel, conditionUsesObs, defaultCondition, defaultTerminalCommand, maxRunProgramArgs, programArgIssue, programArgsIssue, programPathIssue, programVariableIssue, variableReferences, maxTerminalCommandBytes, terminalAppLabels, terminalCommandIssue, terminalDirectoryIssue, defaultConditional, defaultMacro, defaultMultiAction, defaultProfileAction, defaultStepAction, defaultTimerAction, isFaderTemplate, keyLabel, macroDurationLabel, macroDurationMs, macroIssue,
  macroLimits, maxObsSceneBytes, maxTimerLabelBytes,
  namedKeys, obsNameIssue, obsOperationLabels, obsOutputOpLabels, obsReplayBufferOpLabels, obsRecordOpLabels, obsSceneIssue, obsSwitchOpLabels,
  profileDirectionLabels, stepActionTypes, streamlabsAudioMode, streamlabsNameIssue, streamlabsOperationLabels, streamlabsVisibilityOpLabels,
  switchObsOperation, switchStreamlabsOperation, textIssue, timerDuration, timerLabelIssue, timerSeconds,
  timerSoundLabels, urlIssue, maxTwitchMessageChars, twitchMessageChars, twitchMessageIssue,
} from './action-model';
import { maxTwitchFollowerMinutes, maxTwitchMarkerChars, maxTwitchMessageChars, maxTwitchSlowSeconds, maxTwitchTitleChars, minTwitchSlowSeconds, switchTwitchOperation, twitchAdLengths, twitchCategoryIssue, twitchMarkerIssue, twitchModeOpLabels, twitchOperationLabels, twitchTextIssue } from './action-model';
import { actionLabel } from './ui-model';

// Shared with the Rust service tests (profile.rs), so both sides agree on action shapes.
const fixture = JSON.parse(readFileSync(new URL('../../../crates/cooltek-sdk-service/tests/fixtures/actions.json', import.meta.url), 'utf8')) as {
  named_keys: string[]; timer_sounds: string[]; valid: Action[]; invalid: unknown[];
};

describe('timer contract', () => {
  type LooseTimer = { type?: string; seconds?: unknown; label?: unknown; sound?: unknown; actions?: { type?: string }[] };
  // Mirrors the Rust checks for one timer action, so the fixture's invalid entries are explained on this side too.
  const timerAccepted = (action: LooseTimer) =>
    Object.keys(action).every(key => ['type', 'seconds', 'label', 'sound'].includes(key))
    && Number.isInteger(action.seconds) && (action.seconds as number) >= timerSeconds.minimum && (action.seconds as number) <= timerSeconds.maximum
    && (action.label === undefined || (typeof action.label === 'string' && action.label !== '' && timerLabelIssue(action.label) === null))
    && (action.sound === undefined || Object.keys(timerSoundLabels).includes(String(action.sound)));

  it('mirrors the closed sound set in order', () => {
    expect(Object.keys(timerSoundLabels)).toEqual(fixture.timer_sounds);
  });

  it('agrees with the shared fixture on valid and invalid timers', () => {
    const valid = fixture.valid.filter(action => action.type === 'timer');
    expect(valid.length).toBeGreaterThan(0);
    for (const action of valid) expect(timerAccepted(action), JSON.stringify(action)).toBe(true);
    const invalid = (fixture.invalid as LooseTimer[]).filter(action => action.type === 'timer');
    expect(invalid.length).toBeGreaterThan(5);
    for (const action of invalid) expect(timerAccepted(action), JSON.stringify(action)).toBe(false);
    // Never a multi-action step, on either side.
    expect(stepActionTypes.map(([type]) => type)).not.toContain('timer');
    expect((fixture.invalid as LooseTimer[]).some(action => action.type === 'multi_action' && action.actions?.some(step => step.type === 'timer'))).toBe(true);
  });

  it('flags labels the service rejects', () => {
    for (const label of ['', 'Tea', 'Stream break — 5 min', '"; do shell script "id" `id` $(id)', 'é'.repeat(maxTimerLabelBytes / 2)]) {
      expect(timerLabelIssue(label), label).toBeNull();
    }
    for (const label of [' ', ' lead', 'trail ', 'line\nbreak', 'tab\tx', 'rtl‮txt', 'zw​sp', 'x'.repeat(maxTimerLabelBytes + 1)]) {
      expect(timerLabelIssue(label), JSON.stringify(label)).not.toBeNull();
    }
  });

  it('labels timers with their duration and builds a valid default', () => {
    expect(timerDuration(1)).toBe('0:01');
    expect(timerDuration(300)).toBe('5:00');
    expect(timerDuration(3661)).toBe('1:01:01');
    expect(timerDuration(86_400)).toBe('24:00:00');
    expect(actionLabel({ type: 'timer', seconds: 90, label: 'Tea' })).toBe('Timer 1:30 “Tea”');
    expect(actionLabel(defaultTimerAction())).toBe('Timer 5:00');
    expect(timerAccepted(defaultTimerAction() as LooseTimer)).toBe(true);
  });
});

describe('terminal_command contract', () => {
  type LooseTerminal = { type?: string; app?: unknown; command?: unknown; directory?: unknown; actions?: { type?: string }[] };
  // Mirrors the Rust checks for one terminal_command, so the fixture's invalid entries are explained on this side too.
  const terminalAccepted = (action: LooseTerminal) =>
    Object.keys(action).every(key => ['type', 'app', 'command', 'directory'].includes(key))
    && typeof action.app === 'string' && Object.keys(terminalAppLabels).includes(action.app)
    && typeof action.command === 'string' && terminalCommandIssue(action.command) === null
    && (action.directory === undefined || (typeof action.directory === 'string' && action.directory !== '' && terminalDirectoryIssue(action.directory) === null));

  it('agrees with the shared fixture on valid and invalid terminal commands', () => {
    const valid = fixture.valid.filter(action => action.type === 'terminal_command');
    expect(valid.length).toBeGreaterThan(2);
    for (const action of valid) expect(terminalAccepted(action as LooseTerminal), JSON.stringify(action)).toBe(true);
    const invalid = (fixture.invalid as LooseTerminal[]).filter(action => action.type === 'terminal_command');
    expect(invalid.length).toBeGreaterThan(10);
    for (const action of invalid) expect(terminalAccepted(action), JSON.stringify(action)).toBe(false);
    // Never a step, on either side.
    expect(stepActionTypes.map(([type]) => type)).not.toContain('terminal_command');
    expect((fixture.invalid as LooseTerminal[]).some(action => action.type === 'multi_action' && action.actions?.some(step => step.type === 'terminal_command'))).toBe(true);
  });

  it('flags command lines and folders the service rejects', () => {
    for (const command of ['claude', 'codex --model "o3" \'x\' $(pwd) `id` \\', 'é'.repeat(maxTerminalCommandBytes / 2)]) expect(terminalCommandIssue(command), command).toBeNull();
    for (const command of ['', '  ', 'a\nb', 'a\rb', 'tab\tx', 'esc\u001b[2J', 'zw\u200bsp', 'line\u2028sep', 'x'.repeat(maxTerminalCommandBytes + 1)]) {
      expect(terminalCommandIssue(command), JSON.stringify(command)).not.toBeNull();
    }
    for (const directory of ['', '~', '/', '/tmp', '~/', '~/My Code/it\'s']) expect(terminalDirectoryIssue(directory), directory).toBeNull();
    for (const directory of ['code', '~user', ' /tmp', './x', '/tmp\nx', `/${'x'.repeat(maxTerminalCommandBytes)}`]) {
      expect(terminalDirectoryIssue(directory), JSON.stringify(directory)).not.toBeNull();
    }
  });

  it('labels it and starts from claude in Terminal', () => {
    expect(defaultTerminalCommand()).toEqual({ type: 'terminal_command', app: 'terminal', command: 'claude' });
    expect(terminalAccepted(defaultTerminalCommand())).toBe(true);
    expect(actionLabel(defaultTerminalCommand())).toBe('Run “claude” in Terminal');
    expect(actionLabel({ type: 'terminal_command', app: 'iterm2', command: 'codex --full-auto --model o3-pro-max', directory: '~/x' })).toBe("Run “codex --full-auto --mode…” in iTerm2");
  });
});

describe('run_program contract', () => {
  type LooseProgram = { type?: string; program?: unknown; args?: unknown; directory?: unknown; variables?: unknown; actions?: { type?: string }[] };
  // Mirrors the Rust checks for one run_program, so the fixture's invalid entries are explained on this side too.
  const programAccepted = (action: LooseProgram) =>
    Object.keys(action).every(key => ['type', 'program', 'args', 'directory', 'variables'].includes(key))
    && (action.variables === undefined || typeof action.variables === 'boolean')
    && typeof action.program === 'string'
    && (action.args === undefined || (Array.isArray(action.args) && action.args.every(arg => typeof arg === 'string')))
    && (action.directory === undefined || (typeof action.directory === 'string' && action.directory !== ''))
    && programPathIssue(action.program) === null
    && ((action.args ?? []) as string[]).every(arg => programArgIssue(arg) === null && (action.variables !== true || variableReferences(arg) !== null))
    && programArgsIssue((action.args ?? []) as string[]) === null
    && terminalDirectoryIssue(typeof action.directory === 'string' ? action.directory : '') === null;

  it('agrees with the shared fixture on valid and invalid programs', () => {
    const valid = fixture.valid.filter(action => action.type === 'run_program');
    expect(valid.length).toBeGreaterThan(2);
    for (const action of valid) expect(programAccepted(action as LooseProgram), JSON.stringify(action)).toBe(true);
    const invalid = (fixture.invalid as LooseProgram[]).filter(action => action.type === 'run_program');
    expect(invalid.length).toBeGreaterThan(10);
    for (const action of invalid) expect(programAccepted(action), JSON.stringify(action)).toBe(false);
    // A step, on both sides.
    expect(stepActionTypes.map(([type]) => type)).toContain('run_program');
    expect(fixture.valid.some(action => action.type === 'multi_action' && action.actions.some(step => step.type === 'run_program'))).toBe(true);
  });

  it('flags paths and arguments the service rejects', () => {
    for (const path of ['/usr/bin/say', '~/bin/my tool', '/a']) expect(programPathIssue(path), path).toBeNull();
    for (const path of ['', 'say', './say', '~', '~user/x', '/usr/bin/', '/a\nb', 'zw\u200b']) expect(programPathIssue(path), JSON.stringify(path)).not.toBeNull();
    for (const arg of ['', 'on air', '$(id) ~ "q"']) expect(programArgIssue(arg), arg).toBeNull();
    for (const arg of ['a\nb', 'tab\tx', 'x\u2028']) expect(programArgIssue(arg), JSON.stringify(arg)).not.toBeNull();
    expect(programArgsIssue(Array(maxRunProgramArgs).fill('a'))).toBeNull();
    expect(programArgsIssue(Array(maxRunProgramArgs + 1).fill('a'))).not.toBeNull();
    expect(programArgsIssue(Array(9).fill('x'.repeat(512)))).not.toBeNull();
  });

  it('reads {{name}} references the way the service does, and checks them against the declared variables', () => {
    expect(variableReferences('--scene={{scene}}-{{take_2}}{{scene}}')).toEqual(['scene', 'take_2', 'scene']);
    expect(variableReferences('}} plain { text')).toEqual([]);
    for (const broken of ['{{', '{{scene', '{{ scene }}', '{{Scene}}', '{{}}', '{{1x}}', 'a {{b}} {{', '{{{scene}}}']) {
      expect(variableReferences(broken), broken).toBeNull();
      expect(programVariableIssue(broken, ['scene', 'b']), broken).toContain('Each {{ must begin a variable');
    }
    expect(programVariableIssue('--scene={{scene}}', ['scene'])).toBeNull();
    expect(programVariableIssue('{{gone}}', ['scene'])).toBe('Variable gone is not declared.');
  });

  it('labels it and starts from a harmless say', () => {
    const initial = defaultStepAction('run_program');
    expect(initial).toEqual({ type: 'run_program', program: '/usr/bin/say', args: ['Hello'] });
    expect(programAccepted(initial)).toBe(true);
    expect(actionLabel(initial)).toBe('Run say with 1 argument');
    expect(actionLabel({ type: 'run_program', program: '~/bin/lights' })).toBe('Run lights');
  });
});

describe('macro contract', () => {
  type LooseMacro = { type?: string; steps?: unknown };
  type LooseStep = { key?: unknown; modifiers?: unknown; delay_before_ms?: unknown; hold_ms?: unknown };
  // Mirrors the Rust checks for one macro action, so the fixture's entries are explained on this side too.
  const macroAccepted = (action: LooseMacro) => {
    if (action.type !== 'macro' || !Array.isArray(action.steps)) return false;
    const steps = action.steps as LooseStep[];
    if (steps.length < macroLimits.steps.minimum || steps.length > macroLimits.steps.maximum) return false;
    let total = 0;
    for (const step of steps) {
      if (Object.keys(step).some(key => !['key', 'modifiers', 'delay_before_ms', 'hold_ms'].includes(key))) return false;
      const named = namedKeys.some(([name]) => name === step.key);
      const literal = typeof step.key === 'string' && step.key.length === 1 && /[a-z0-9 ]/i.test(step.key);
      if (!literal && !named) return false;
      if (!Array.isArray(step.modifiers) || step.modifiers.length > 4 || new Set(step.modifiers.map(String)).size !== step.modifiers.length) return false;
      if (!Number.isInteger(step.delay_before_ms) || (step.delay_before_ms as number) > macroLimits.delayMs.maximum) return false;
      if (!Number.isInteger(step.hold_ms) || (step.hold_ms as number) > macroLimits.holdMs.maximum) return false;
      total += (step.delay_before_ms as number) + (step.hold_ms as number);
      if (total > macroLimits.durationMs) return false;
    }
    return true;
  };

  it('agrees with the shared fixture on valid and invalid macros', () => {
    const valid = fixture.valid.filter(action => action.type === 'macro');
    expect(valid.length).toBeGreaterThan(0);
    for (const action of valid) expect(macroAccepted(action), JSON.stringify(action)).toBe(true);
    const invalid = (fixture.invalid as LooseMacro[]).filter(action => action.type === 'macro');
    expect(invalid.length).toBeGreaterThan(3);
    for (const action of invalid) expect(macroAccepted(action), JSON.stringify(action)).toBe(false);
    // Never a multi-action step, on either side.
    expect(stepActionTypes.map(([type]) => type)).not.toContain('macro');
  });

  it('names every key the Mac can send, including the keypad and the media keys', () => {
    expect(keyLabel('keypad_enter')).toBe('Keypad Enter');
    expect(keyLabel('keypad_0')).toBe('Keypad 0');
    expect(keyLabel('play_pause')).toBe('Play/Pause media key');
    expect(keyLabel(' ')).toBe('Space');
    expect(keyLabel('c')).toBe('C');
  });

  it('says why a macro is refused and what it plans to spend', () => {
    expect(macroIssue([])).toContain('1 to 64 keystrokes');
    expect(macroIssue([{ key: 'a', modifiers: [], delay_before_ms: 0, hold_ms: 0 }])).toBeNull();
    expect(macroIssue([{ key: 'play_pause', modifiers: [], delay_before_ms: 0, hold_ms: 0 }])).toContain('media keys cannot be macro keys');
    expect(macroIssue([{ key: '"', modifiers: [], delay_before_ms: 0, hold_ms: 0 }])).toContain('pick a key');
    expect(macroIssue([{ key: 'a', modifiers: ['command', 'command'], delay_before_ms: 0, hold_ms: 0 }])).toContain('each modifier once');
    expect(macroIssue([{ key: 'a', modifiers: [], delay_before_ms: 10001, hold_ms: 0 }])).toContain('wait must be 0 to 10,000 ms');
    expect(macroIssue([{ key: 'a', modifiers: [], delay_before_ms: 0, hold_ms: 5001 }])).toContain('hold must be 0 to 5,000 ms');
    const steps = Array.from({ length: 3 }, () => ({ key: 'a', modifiers: [], delay_before_ms: 10000, hold_ms: 5000 }));
    expect(macroIssue(steps)).toContain('total at most 0:30');
    expect(macroDurationLabel(80)).toBe('0:00.1');
    expect(macroDurationLabel(30_000)).toBe('0:30');
    expect(macroDurationMs(steps)).toBe(45_000);
    expect(macroAccepted(defaultMacro())).toBe(true);
  });
});

describe('action contract', () => {
  it('mirrors the Rust named-key allow-list in order', () => {
    expect(namedKeys.map(([name]) => name)).toEqual(fixture.named_keys);
  });

  it('labels every valid fixture action without throwing', () => {
    for (const action of fixture.valid) expect(actionLabel(action)).not.toBe('');
    expect(actionLabel({ type: 'shortcut', key: 'arrow_left', modifiers: ['command', 'shift'] })).toBe('Command + Shift + Left Arrow');
    expect(actionLabel({ type: 'media', command: 'next_track' })).toBe('Next track');
    expect(actionLabel({ type: 'system', command: 'screenshot' })).toBe('Screenshot to clipboard');
    expect(actionLabel({ type: 'open_url', url: 'https://example.com' })).toBe('Open https://example.com');
    expect(actionLabel({ type: 'text', text: 'Hello\nthere, this is a long snippet', press_enter: true })).toBe('Paste “Hello there, this is a l…” + Return');
    expect(actionLabel(defaultMultiAction())).toBe('2 actions: Toggle output mute, then Command + C');
    expect(actionLabel({ type: 'profile', direction: 'previous' })).toBe('Previous profile');
    expect(actionLabel(defaultProfileAction())).toBe('Next profile');
  });

  it('mirrors the closed set of profile directions in the fixture', () => {
    const directions = fixture.valid.flatMap(action => action.type === 'profile' ? [action.direction] : []);
    expect(directions).toEqual(Object.keys(profileDirectionLabels));
    // Profile keys are never multi-action steps.
    expect(stepActionTypes.map(([type]) => type)).not.toContain('profile');
    const invalid = fixture.invalid as { type?: string; direction?: unknown; actions?: { type?: string }[] }[];
    expect(invalid.some(action => action.type === 'multi_action' && action.actions?.some(step => step.type === 'profile'))).toBe(true);
    // Each invalid profile action has a direction outside the set or a field the service refuses (no select by name).
    for (const action of invalid.filter(action => action.type === 'profile')) {
      const strict = Object.keys(action).every(key => key === 'type' || key === 'direction');
      expect(strict && Object.keys(profileDirectionLabels).includes(String(action.direction)), JSON.stringify(action)).toBe(false);
    }
  });

  it('builds default step actions that are themselves valid fixture shapes', () => {
    for (const [type] of stepActionTypes) {
      const action = defaultStepAction(type);
      expect(action.type).toBe(type);
      if (action.type === 'open_url') expect(urlIssue(action.url)).toBeNull();
      if (action.type === 'text') expect(textIssue(action.text)).toBeNull();
    }
    expect(stepActionTypes.map(([type]) => type)).not.toContain('multi_action');
  });

  it('labels named and literal keys', () => {
    expect(keyLabel('f20')).toBe('F20');
    expect(keyLabel('page_up')).toBe('Page Up');
    expect(keyLabel(' ')).toBe('Space');
    expect(keyLabel('q')).toBe('Q');
  });
});

describe('twitch chat message', () => {
  it('agrees with the shared fixture and the Rust rules', () => {
    type Loose = { type?: string; message?: unknown; [key: string]: unknown };
    const strictlyValid = (action: Loose) => Object.keys(action).every(key => key === 'type' || key === 'message')
      && typeof action.message === 'string' && twitchMessageIssue(action.message) === null;
    const valid = (fixture.valid as Loose[]).filter(action => action.type === 'twitch_chat_message');
    expect(valid.length).toBeGreaterThan(1);
    for (const action of valid) expect(strictlyValid(action), JSON.stringify(action)).toBe(true);
    const invalid = (fixture.invalid as Loose[]).filter(action => action.type === 'twitch_chat_message');
    expect(invalid.length).toBeGreaterThan(5);
    for (const action of invalid) expect(strictlyValid(action), JSON.stringify(action)).toBe(false);
    // As a step of a sequence it is valid in the fixture.
    expect((fixture.valid as { type: string; actions?: Loose[] }[]).some(action => action.type === 'multi_action' && action.actions?.some(step => step.type === 'twitch_chat_message'))).toBe(true);
  });
  it('counts characters as Twitch does and bounds bytes', () => {
    expect(maxTwitchMessageChars).toBe(500);
    expect(twitchMessageChars('😀ż')).toBe(2);
    expect(twitchMessageIssue('😀'.repeat(500))).toBeNull();
    expect(twitchMessageIssue('ż'.repeat(500))).toBeNull();
    expect(twitchMessageIssue('x'.repeat(501))).toMatch(/500 characters/);
    for (const message of ['', '   ', ' padded', 'padded ', 'two\nlines', 'tab\there', 'bell\u0007', 'zero\u200bwidth', 'bidi\u202eflip']) {
      expect(twitchMessageIssue(message), JSON.stringify(message)).not.toBeNull();
    }
    for (const message of ['Be right back!', 'Zażółć "gęślą" 🎥 <b>&amp;', 'x']) expect(twitchMessageIssue(message), message).toBeNull();
    expect(actionLabel({ type: 'twitch_chat_message', message: 'Starting in five minutes, grab a drink' })).toBe('Twitch chat “Starting in five minutes…”');
  });
});

describe('inline action hints', () => {
  it('flags URLs the service rejects', () => {
    for (const url of ['https://example.com', 'http://localhost:8080/x?y=1#z']) expect(urlIssue(url)).toBeNull();
    for (const url of ['', 'example.com', 'ftp://example.com', 'javascript:alert(1)', 'https://', 'https://user:pw@example.com',
      'https://example.com/"; do shell script "id"', 'https://exa mple.com', `https://example.com/${'a'.repeat(2048)}`]) {
      expect(urlIssue(url), url).not.toBeNull();
    }
  });

  it('flags text the service rejects', () => {
    expect(textIssue('line\n\ttab')).toBeNull();
    expect(textIssue('"; do shell script "id"')).toBeNull();
    for (const text of ['', 'bell\u0007', 'cr\r', 'esc\u001b[0m', 'x'.repeat(2049), 'é'.repeat(1025)]) expect(textIssue(text), JSON.stringify(text)).not.toBeNull();
  });

  it('rejects invisible format and separator characters like the Rust validator', () => {
    const invisible: number[] = [];
    for (let code = 0x200b; code <= 0x200f; code++) invisible.push(code);
    for (let code = 0x202a; code <= 0x202e; code++) invisible.push(code);
    for (let code = 0x2060; code <= 0x2069; code++) invisible.push(code);
    invisible.push(0x2028, 0x2029, 0xfeff, 0x00ad, 0x061c, 0x180e, 0x206f, 0xfff9, 0xe0001, 0xe0041);
    for (const code of invisible) expect(textIssue(`safe${String.fromCodePoint(code)}text`), code.toString(16)).toMatch(/invisible/);
    for (const text of ['Zażółć gęślą jaźń ĄĆĘŁŃÓŚŹŻ', 'Thanks! 🎉👍', 'heart ❤\u{FE0F} (with variation selector)', 'flag 🇵🇱', '日本語 ελληνικά русский', 'tab\tand\nnewline']) {
      expect(textIssue(text), text).toBeNull();
    }
    expect(textIssue('family 👨\u{200D}👩\u{200D}👧')).not.toBeNull();
  });

  it('agrees with the shared fixture on text snippets', () => {
    for (const action of fixture.valid) if (action.type === 'text') expect(textIssue(action.text), action.text).toBeNull();
    const invalid = fixture.invalid.filter((action): action is { type: 'text'; text: string } => (action as { type?: string }).type === 'text');
    expect(invalid.length).toBeGreaterThan(0);
    for (const action of invalid) expect(textIssue(action.text), JSON.stringify(action.text)).not.toBeNull();
  });
});

describe('obs source actions', () => {
  it('offers studio mode, the transition, filters and source visibility with safe defaults', () => {
    expect(stepActionTypes.map(([type]) => type)).toEqual(expect.arrayContaining(['obs_studio_mode', 'obs_transition', 'obs_filter', 'obs_source_visibility']));
    expect(defaultStepAction('obs_studio_mode')).toEqual({ type: 'obs_studio_mode', op: 'toggle' });
    expect(defaultStepAction('obs_transition')).toEqual({ type: 'obs_transition' });
    const filter = defaultStepAction('obs_filter') as { source: string; filter: string };
    const visibility = defaultStepAction('obs_source_visibility') as { scene: string; source: string };
    for (const [name, what] of [[filter.source, 'source'], [filter.filter, 'filter'], [visibility.scene, 'scene'], [visibility.source, 'source']] as const) expect(obsNameIssue(name, what)).toBeNull();
    expect(Object.keys(obsSwitchOpLabels)).toEqual(['toggle', 'on', 'off']);
    expect(actionLabel({ type: 'obs_studio_mode', op: 'on' })).toBe('OBS studio mode: Turn on');
    expect(actionLabel({ type: 'obs_transition' })).toBe('OBS studio transition');
    expect(actionLabel({ type: 'obs_filter', source: 'Cam', filter: 'Blur', op: 'off' })).toBe('OBS filter “Blur”: Turn off');
    expect(actionLabel({ type: 'obs_source_visibility', scene: 'Live', source: 'x'.repeat(40), op: 'toggle' })).toBe(`OBS source “${'x'.repeat(24)}…”: Toggle`);
    // Clipped by code points: an emoji at the cut is kept whole.
    expect(actionLabel({ type: 'obs_filter', source: 'Cam', filter: `${'x'.repeat(23)}🎥tail`, op: 'on' })).toBe(`OBS filter “${'x'.repeat(23)}🎥…”: Turn on`);
  });

  it('applies the scene-name rules to every name and says which kind it wants', () => {
    for (const what of ['scene', 'source', 'filter'] as const) {
      expect(obsNameIssue('Camera', what)).toBeNull();
      expect(obsNameIssue('x'.repeat(maxObsSceneBytes), what)).toBeNull();
      expect(obsNameIssue('', what)).toContain(`OBS ${what} name`);
      for (const bad of ['   ', 'x'.repeat(maxObsSceneBytes + 1), 'line\nbreak', 'zero\u200Bwidth', 'bidi\u202E']) expect(obsNameIssue(bad, what), JSON.stringify(bad)).not.toBeNull();
    }
    expect(obsSceneIssue('')).toBe(obsNameIssue('', 'scene'));
  });

  it('agrees with the shared fixture on which source actions are valid', () => {
    const names = (action: Record<string, unknown>) => (['scene', 'source', 'filter'] as const).filter(key => key in action);
    const strictlyValid = (action: Record<string, unknown>) => {
      const type = String(action.type);
      const allowed: Record<string, string[]> = { obs_studio_mode: ['type', 'op'], obs_transition: ['type'], obs_filter: ['type', 'source', 'filter', 'op'], obs_source_visibility: ['type', 'scene', 'source', 'op'] };
      if (!(type in allowed)) return null;
      const required = allowed[type];
      if (Object.keys(action).some(key => !required.includes(key)) || required.some(key => !(key in action))) return false;
      if ('op' in action && !['toggle', 'on', 'off'].includes(String(action.op))) return false;
      return names(action).every(key => typeof action[key] === 'string' && obsNameIssue(action[key] as string, key) === null);
    };
    for (const action of fixture.valid as Record<string, unknown>[]) if (strictlyValid(action) !== null) expect(strictlyValid(action), JSON.stringify(action)).toBe(true);
    const invalid = (fixture.invalid as Record<string, unknown>[]).filter(action => strictlyValid(action) !== null);
    expect(invalid.length).toBeGreaterThan(8);
    for (const action of invalid) expect(strictlyValid(action), JSON.stringify(action)).toBe(false);
  });
});

describe('obs scene collection and profile', () => {
  it('offers both as steps with valid defaults and clipped labels', () => {
    expect(stepActionTypes.map(([type]) => type)).toEqual(expect.arrayContaining(['obs_scene_collection', 'obs_profile']));
    const collection = defaultStepAction('obs_scene_collection') as { name: string };
    const profile = defaultStepAction('obs_profile') as { name: string };
    expect(obsNameIssue(collection.name, 'scene collection')).toBeNull();
    expect(obsNameIssue(profile.name, 'profile')).toBeNull();
    expect(obsNameIssue('', 'profile')).toContain('OBS profile name');
    expect(obsNameIssue('', 'scene collection')).toContain('OBS scene collection name');
    expect(actionLabel({ type: 'obs_scene_collection', name: 'Show' })).toBe('OBS scene collection “Show”');
    expect(actionLabel({ type: 'obs_profile', name: 'x'.repeat(40) })).toBe(`OBS profile “${'x'.repeat(24)}…”`);
  });

  it('agrees with the shared fixture on which of them are valid', () => {
    const strict = (action: Record<string, unknown>) => Object.keys(action).sort().join() === 'name,type' && typeof action.name === 'string' && obsNameIssue(action.name, 'profile') === null;
    const mine = (list: unknown) => (list as Record<string, unknown>[]).filter(action => action.type === 'obs_scene_collection' || action.type === 'obs_profile');
    expect(mine(fixture.valid).length).toBe(2);
    for (const action of mine(fixture.valid)) expect(strict(action), JSON.stringify(action)).toBe(true);
    expect(mine(fixture.invalid).length).toBeGreaterThan(3);
    for (const action of mine(fixture.invalid)) expect(strict(action), JSON.stringify(action)).toBe(false);
  });
});

describe('obs outputs', () => {
  it('offers the virtual camera and the replay buffer with closed operation sets, as steps and top-level actions', () => {
    expect(stepActionTypes.map(([type]) => type)).toEqual(expect.arrayContaining(['obs_virtual_camera', 'obs_replay_buffer']));
    expect(defaultStepAction('obs_virtual_camera')).toEqual({ type: 'obs_virtual_camera', op: 'toggle' });
    expect(defaultStepAction('obs_replay_buffer')).toEqual({ type: 'obs_replay_buffer', op: 'save' });
    expect(Object.keys(obsOutputOpLabels)).toEqual(['toggle', 'start', 'stop']);
    expect(Object.keys(obsReplayBufferOpLabels)).toEqual(['toggle', 'start', 'stop', 'save']);
    expect(actionLabel({ type: 'obs_virtual_camera', op: 'stop' })).toBe('OBS virtual camera: Stop');
    expect(actionLabel({ type: 'obs_replay_buffer', op: 'save' })).toBe('OBS replay buffer: Save the last seconds');
  });

  it('keeps the fixture and the labels in step', () => {
    const ops = (type: string) => fixture.valid.filter(action => action.type === type).flatMap(action => ('op' in action ? [String(action.op)] : []));
    expect(ops('obs_virtual_camera').sort()).toEqual(Object.keys(obsOutputOpLabels).sort());
    expect(ops('obs_replay_buffer').sort()).toEqual(Object.keys(obsReplayBufferOpLabels).sort());
    expect([...new Set(ops('obs_stream'))].sort()).toEqual(Object.keys(obsOutputOpLabels).sort());
    expect(ops('obs_record').sort()).toEqual(Object.keys(obsRecordOpLabels).sort());
  });

  it('offers mute, volume step and media source steps with their defaults and labels', () => {
    expect(defaultStepAction('obs_input_mute')).toMatchObject({ type: 'obs_input_mute', op: 'toggle' });
    expect(defaultStepAction('obs_adjust_input_volume')).toMatchObject({ type: 'obs_adjust_input_volume', step_db: 3 });
    expect(defaultStepAction('obs_media_source')).toMatchObject({ type: 'obs_media_source', op: 'play_pause' });
    expect(actionLabel({ type: 'obs_input_mute', input: 'Mic', op: 'mute' })).toBe('OBS input “Mic”: Mute');
    expect(actionLabel({ type: 'obs_adjust_input_volume', input: 'Mic', step_db: -3 })).toBe('OBS input “Mic” -3 dB');
    expect(actionLabel({ type: 'obs_media_source', input: 'Intro', op: 'play_stop' })).toBe('OBS media “Intro”: Play / stop');
  });

  it('offers the stream and the recording as steps with their own operation sets', () => {
    expect(defaultStepAction('obs_stream')).toEqual({ type: 'obs_stream', op: 'toggle' });
    expect(defaultStepAction('obs_record')).toEqual({ type: 'obs_record', op: 'toggle' });
    expect(actionLabel({ type: 'obs_stream', op: 'start' })).toBe('OBS stream: Start');
    expect(actionLabel({ type: 'obs_record', op: 'toggle_pause' })).toBe('OBS recording: Pause or resume');
  });
});

describe('obs_scene', () => {
  it('mirrors the Rust scene-name rules, including the shared fixture', () => {
    for (const scene of ['Live', '  padded  ', 'Zażółć 🎥 "quoted" {json}', 'x'.repeat(maxObsSceneBytes)]) expect(obsSceneIssue(scene), scene).toBeNull();
    for (const scene of ['', '   ', 'x'.repeat(maxObsSceneBytes + 1), 'é'.repeat(maxObsSceneBytes / 2 + 1), 'line\nbreak', 'tab\t', 'nul\u0000', 'esc\u001b[0m', 'zero\u200Bwidth', 'bidi\u202E', 'sep\u2028', 'bom\uFEFF']) {
      expect(obsSceneIssue(scene), JSON.stringify(scene)).not.toBeNull();
    }
    for (const action of fixture.valid) if (action.type === 'obs_scene') expect(obsSceneIssue(action.scene), action.scene).toBeNull();
    const invalid = (fixture.invalid as { type?: string; scene?: unknown }[]).filter(action => action.type === 'obs_scene');
    expect(invalid.length).toBeGreaterThan(0);
    for (const action of invalid) {
      // Either the name fails the shared rule, or the shape carries a field the service refuses.
      const strict = Object.keys(action).every(key => key === 'type' || key === 'scene') && typeof action.scene === 'string';
      expect(strict && obsSceneIssue(action.scene as string) === null, JSON.stringify(action)).toBe(false);
    }
  });

  it('is a multi-action step type with a valid default and a label', () => {
    expect(stepActionTypes.map(([type]) => type)).toContain('obs_scene');
    const action = defaultStepAction('obs_scene');
    expect(action).toEqual({ type: 'obs_scene', scene: 'Scene' });
    expect(obsSceneIssue((action as { scene: string }).scene)).toBeNull();
    expect(actionLabel({ type: 'obs_scene', scene: 'Starting soon' })).toBe('OBS scene “Starting soon”');
    expect(actionLabel({ type: 'obs_scene', scene: 'x'.repeat(40) })).toBe(`OBS scene “${'x'.repeat(24)}…”`);
  });
});

describe('obs operations', () => {
  it('names the nine obs step actions as editor operations', () => {
    const obsTypes = stepActionTypes.map(([type]) => type).filter(type => type.startsWith('obs_'));
    expect(Object.keys(obsOperationLabels)).toEqual(obsTypes);
  });

  it('switches operation, keeping the names both operations share', () => {
    expect(switchObsOperation({ type: 'obs_scene', scene: 'Live' }, 'obs_source_visibility'))
      .toEqual({ type: 'obs_source_visibility', scene: 'Live', source: 'Source', op: 'toggle' });
    // Operation settings reset; names the new operation does not have are dropped.
    expect(switchObsOperation({ type: 'obs_filter', source: 'Cam', filter: 'Blur', op: 'off' }, 'obs_source_visibility'))
      .toEqual({ type: 'obs_source_visibility', scene: 'Scene', source: 'Cam', op: 'toggle' });
    expect(switchObsOperation({ type: 'obs_scene', scene: 'Live' }, 'obs_replay_buffer'))
      .toEqual({ type: 'obs_replay_buffer', op: 'save' });
    expect(switchObsOperation({ type: 'obs_profile', name: 'Streaming' }, 'obs_scene_collection'))
      .toEqual({ type: 'obs_scene_collection', name: 'Streaming' });
    expect(switchObsOperation({ type: 'obs_transition' }, 'obs_scene')).toEqual({ type: 'obs_scene', scene: 'Scene' });
    // A carried name still passes the checks the editor shows.
    const switched = switchObsOperation({ type: 'obs_scene_collection', name: 'Stream deck' }, 'obs_profile');
    expect(obsNameIssue((switched as { name: string }).name, 'profile')).toBeNull();
  });
});

describe('obs input volume', () => {
  it('offers a step with a valid default and a label naming the input and level', () => {
    expect(stepActionTypes.map(([type]) => type)).toContain('obs_set_input_volume');
    const action = defaultStepAction('obs_set_input_volume') as { input: string; percent: number };
    expect(obsNameIssue(action.input, 'input')).toBeNull();
    expect(action.percent).toBe(100);
    expect(actionLabel({ type: 'obs_set_input_volume', input: 'Mic', percent: 40 })).toBe('Set OBS input “Mic” to 40%');
    expect(actionLabel({ type: 'obs_input_volume_from_position', input: 'Mic' })).toBe('Follow fader position for OBS input “Mic”');
    expect(obsNameIssue('', 'input')).toContain('OBS input name');
  });

  it('keeps the input name when switching operation to another that has one', () => {
    expect(switchObsOperation({ type: 'obs_set_input_volume', input: 'Desktop', percent: 20 }, 'obs_set_input_volume'))
      .toEqual({ type: 'obs_set_input_volume', input: 'Desktop', percent: 100 });
    expect(switchObsOperation({ type: 'obs_scene', scene: 'Live' }, 'obs_set_input_volume'))
      .toEqual({ type: 'obs_set_input_volume', input: 'Mic/Aux', percent: 100 });
  });

  it('recognises both fader templates', () => {
    expect(isFaderTemplate({ type: 'volume_from_position' })).toBe(true);
    expect(isFaderTemplate({ type: 'obs_input_volume_from_position' })).toBe(true);
    expect(isFaderTemplate({ type: 'mic_input_volume_from_position' })).toBe(true);
    expect(actionLabel({ type: 'mic_input_volume_from_position' })).toBe('Follow fader position for microphone volume');
    expect(isFaderTemplate({ type: 'obs_set_input_volume' })).toBe(false);
    expect(isFaderTemplate(null)).toBe(false);
  });

  it('describes conditions and starts a conditional that needs no OBS', () => {
    expect(conditionLabel({ obs_recording: true })).toBe('OBS is recording');
    expect(conditionLabel({ obs_recording: false })).toBe('OBS is not recording');
    expect(conditionLabel({ obs_virtual_camera: false })).toBe('the OBS virtual camera is off');
    expect(conditionLabel({ output_muted: true })).toBe('the output is muted');
    expect(conditionLabel({ output_volume_at_least: 40 })).toBe('the output volume is at least 40%');
    expect(conditionUsesObs({ obs_streaming: true })).toBe(true);
    expect(conditionUsesObs({ output_muted: true })).toBe(false);
    expect(conditionUsesObs({ output_volume_at_least: 5 })).toBe(false);
    expect(conditionLabel({ timer_running: true })).toBe('a timer is running');
    expect(conditionLabel({ timer_running: false })).toBe('no timer is running');
    expect(conditionUsesObs({ timer_running: true })).toBe(false);
    expect(defaultCondition('timer_running')).toEqual({ timer_running: true });
    expect(conditionLabel({ focused_app: 'com.apple.Safari' })).toBe('the front app is com.apple.Safari');
    expect(conditionUsesObs({ focused_app: 'com.apple.Safari' })).toBe(false);
    expect(defaultCondition('focused_app')).toEqual({ focused_app: 'com.apple.finder' });
    expect(defaultCondition('output_volume_at_least')).toEqual({ output_volume_at_least: 50 });
    expect(defaultCondition('obs_replay_buffer')).toEqual({ obs_replay_buffer: true });
    expect(defaultConditional()).toEqual({ type: 'conditional', when: { output_muted: true }, then: [{ type: 'toggle_mute' }] });
    expect(actionLabel({ type: 'conditional', when: { obs_recording: true }, then: [{ type: 'obs_record', op: 'stop' }], else: [{ type: 'obs_record', op: 'start' }] }))
      .toBe('If OBS is recording: OBS recording: Stop; otherwise OBS recording: Start');
    expect(actionLabel(defaultConditional() as never)).toBe('If the output is muted: Toggle output mute');
  });

  it('combines conditions with AND / OR and reads a single one as a list of one', () => {
    expect(conditionLabel({ all: [{ output_muted: false }, { obs_streaming: true }] })).toBe('the output is not muted and OBS is streaming');
    expect(conditionLabel({ any: [{ output_muted: true }, { output_volume_at_least: 10 }] })).toBe('the output is muted or the output volume is at least 10%');
    expect(conditionUsesObs({ all: [{ output_muted: true }, { obs_streaming: true }] })).toBe(true);
    expect(conditionUsesObs({ any: [{ output_muted: true }, { output_volume_at_least: 10 }] })).toBe(false);
  });
});

describe('streamlabs actions', () => {
  type Loose = Record<string, unknown>;
  // Mirrors the Rust shape and name checks of the seven streamlabs_* actions, so the shared fixture is explained on this side too.
  const fields: Record<string, { required: string[]; optional?: string[] }> = {
    streamlabs_record: { required: ['type'] }, streamlabs_stream: { required: ['type'], optional: ['confirm'] },
    streamlabs_studio_mode: { required: ['type'] }, streamlabs_transition: { required: ['type'] },
    streamlabs_scene: { required: ['type', 'scene'], optional: ['collection'] },
    streamlabs_source_visibility: { required: ['type', 'scene', 'source', 'op'] }, streamlabs_audio: { required: ['type', 'source', 'op'] },
  };
  const audioOpValid = (op: unknown) => {
    if (typeof op !== 'object' || op === null || Object.keys(op).length !== 1) return false;
    const { set, adjust, mute } = op as Loose;
    if ('set' in op) return Number.isInteger(set) && (set as number) >= 0 && (set as number) <= 100;
    if ('adjust' in op) return Number.isInteger(adjust) && adjust !== 0 && (adjust as number) >= -100 && (adjust as number) <= 100;
    return 'mute' in op && ['toggle', 'mute', 'unmute'].includes(String(mute));
  };
  const strictlyValid = (action: Loose): boolean | null => {
    const spec = fields[String(action.type)];
    if (!spec) return null;
    const allowed = [...spec.required, ...(spec.optional ?? [])];
    if (Object.keys(action).some(key => !allowed.includes(key)) || spec.required.some(key => !(key in action))) return false;
    if ('confirm' in action && action.confirm !== 'press_twice') return false;
    if (action.type === 'streamlabs_source_visibility' && !Object.keys(streamlabsVisibilityOpLabels).includes(String(action.op))) return false;
    if (action.type === 'streamlabs_audio' && !audioOpValid(action.op)) return false;
    return (['scene', 'source', 'collection'] as const).filter(key => key in action)
      .every(key => typeof action[key] === 'string' && streamlabsNameIssue(action[key] as string, key === 'collection' ? 'scene collection' : key) === null);
  };

  it('agrees with the shared fixture on which Streamlabs actions are valid', () => {
    const mine = (list: unknown) => (list as Loose[]).filter(action => strictlyValid(action) !== null);
    expect(new Set(mine(fixture.valid).map(action => action.type))).toEqual(new Set(Object.keys(fields)));
    for (const action of mine(fixture.valid)) expect(strictlyValid(action), JSON.stringify(action)).toBe(true);
    expect(mine(fixture.invalid).length).toBeGreaterThan(20);
    for (const action of mine(fixture.invalid)) expect(strictlyValid(action), JSON.stringify(action)).toBe(false);
    // press_twice is a key's own safeguard: the service refuses a multi-action step that carries it.
    expect((fixture.invalid as { type?: string; actions?: Loose[] }[]).some(action => action.type === 'multi_action'
      && action.actions?.some(step => step.type === 'streamlabs_stream' && step.confirm === 'press_twice'))).toBe(true);
  });

  it('offers the seven operations as steps with valid defaults and one Operation list', () => {
    const types = stepActionTypes.map(([type]) => type).filter(type => type.startsWith('streamlabs_'));
    expect(types.sort()).toEqual(Object.keys(fields).sort());
    expect(Object.keys(streamlabsOperationLabels).sort()).toEqual(types);
    for (const type of types) expect(strictlyValid(defaultStepAction(type) as unknown as Loose), type).toBe(true);
    expect(defaultStepAction('streamlabs_audio')).toEqual({ type: 'streamlabs_audio', source: 'Mic/Aux', op: { mute: 'toggle' } });
    expect(streamlabsAudioMode({ set: 40 })).toBe('set');
    expect(streamlabsAudioMode({ adjust: -5 })).toBe('adjust');
    expect(streamlabsAudioMode({ mute: 'unmute' })).toBe('mute');
  });

  it('switches operation, keeping the scene and source names both share', () => {
    expect(switchStreamlabsOperation({ type: 'streamlabs_scene', scene: 'Live', collection: 'Podcast' }, 'streamlabs_source_visibility'))
      .toEqual({ type: 'streamlabs_source_visibility', scene: 'Live', source: 'Source', op: 'toggle' });
    expect(switchStreamlabsOperation({ type: 'streamlabs_source_visibility', scene: 'Live', source: 'Mic', op: 'hide' }, 'streamlabs_audio'))
      .toEqual({ type: 'streamlabs_audio', source: 'Mic', op: { mute: 'toggle' } });
    // The collection is the scene operation's own setting and is dropped like the other operation settings.
    expect(switchStreamlabsOperation({ type: 'streamlabs_scene', scene: 'Live', collection: 'Podcast' }, 'streamlabs_scene'))
      .toEqual({ type: 'streamlabs_scene', scene: 'Live' });
    expect(switchStreamlabsOperation({ type: 'streamlabs_stream', confirm: 'press_twice' }, 'streamlabs_record')).toEqual({ type: 'streamlabs_record' });
  });

  it('applies the OBS name rules with Streamlabs wording', () => {
    expect(streamlabsNameIssue('', 'audio source')).toBe('Enter the Streamlabs audio source name exactly as it appears in Streamlabs.');
    expect(streamlabsNameIssue('x'.repeat(maxObsSceneBytes), 'scene')).toBeNull();
    for (const bad of ['   ', 'x'.repeat(maxObsSceneBytes + 1), 'line\nbreak', 'zero\u200Bwidth']) expect(streamlabsNameIssue(bad, 'source'), JSON.stringify(bad)).not.toBeNull();
  });

  it('labels every operation, clipping names like the OBS labels', () => {
    expect(actionLabel({ type: 'streamlabs_record' })).toBe('Streamlabs recording: Toggle');
    expect(actionLabel({ type: 'streamlabs_stream', confirm: 'press_twice' })).toBe('Streamlabs stream: Toggle (press twice)');
    expect(actionLabel({ type: 'streamlabs_studio_mode' })).toBe('Streamlabs studio mode: Toggle');
    expect(actionLabel({ type: 'streamlabs_transition' })).toBe('Streamlabs studio transition');
    expect(actionLabel({ type: 'streamlabs_scene', scene: 'Live' })).toBe('Streamlabs scene “Live”');
    expect(actionLabel({ type: 'streamlabs_scene', scene: 'Live', collection: 'Podcast' })).toBe('Streamlabs scene “Live” in “Podcast”');
    expect(actionLabel({ type: 'streamlabs_source_visibility', scene: 'Live', source: 'x'.repeat(40), op: 'hide' })).toBe(`Streamlabs source “${'x'.repeat(24)}…”: Hide`);
    expect(actionLabel({ type: 'streamlabs_audio', source: 'Mic', op: { set: 40 } })).toBe('Streamlabs audio “Mic”: Set to 40%');
    expect(actionLabel({ type: 'streamlabs_audio', source: 'Mic', op: { adjust: 5 } })).toBe('Streamlabs audio “Mic”: +5%');
    expect(actionLabel({ type: 'streamlabs_audio', source: 'Mic', op: { mute: 'unmute' } })).toBe('Streamlabs audio “Mic”: Unmute');
  });
});

describe('twitch actions', () => {
  type Loose = Record<string, unknown>;
  // Mirrors the Rust shape and validation checks of the twelve twitch_* actions (profile.rs), so the shared fixture is
  // explained on this side too.
  const fields: Record<string, { required: string[]; optional?: string[] }> = {
    twitch_chat_message: { required: ['type', 'message'] },
    twitch_clear_chat: { required: ['type'] },
    twitch_emote_mode: { required: ['type', 'op'] },
    twitch_followers_mode: { required: ['type', 'op', 'duration_minutes'] },
    twitch_slow_mode: { required: ['type', 'op', 'duration_seconds'] },
    twitch_subscriber_mode: { required: ['type', 'op'] },
    twitch_shield_mode: { required: ['type', 'op'] },
    twitch_play_ad: { required: ['type', 'length_seconds'] },
    twitch_set_stream_info: { required: ['type', 'title'], optional: ['category'] },
    twitch_create_stream_marker: { required: ['type'], optional: ['description'] },
    twitch_create_clip: { required: ['type'] },
    twitch_open_last_clip: { required: ['type'] },
  };
  const strictlyValid = (action: Loose): boolean | null => {
    const spec = fields[String(action.type)];
    if (!spec) return null;
    const allowed = [...spec.required, ...(spec.optional ?? [])];
    if (Object.keys(action).some(key => !allowed.includes(key)) || spec.required.some(key => !(key in action))) return false;
    if ('op' in action && !Object.keys(twitchModeOpLabels).includes(String(action.op))) return false;
    if (action.type === 'twitch_chat_message' && twitchTextIssue(String(action.message), maxTwitchMessageChars, 'empty') !== null) return false;
    if (action.type === 'twitch_followers_mode' && !(Number.isInteger(action.duration_minutes) && (action.duration_minutes as number) >= 0 && (action.duration_minutes as number) <= maxTwitchFollowerMinutes)) return false;
    if (action.type === 'twitch_slow_mode' && !(Number.isInteger(action.duration_seconds) && (action.duration_seconds as number) >= minTwitchSlowSeconds && (action.duration_seconds as number) <= maxTwitchSlowSeconds)) return false;
    if (action.type === 'twitch_play_ad' && !twitchAdLengths.includes(Number(action.length_seconds))) return false;
    if (action.type === 'twitch_set_stream_info') {
      if (twitchTextIssue(String(action.title), maxTwitchTitleChars, 'empty') !== null) return false;
      if ('category' in action && (typeof action.category !== 'string' || twitchCategoryIssue(action.category) !== null)) return false;
    }
    if (action.type === 'twitch_create_stream_marker' && 'description' in action && (typeof action.description !== 'string' || twitchMarkerIssue(action.description) !== null)) return false;
    return true;
  };

  it('agrees with the shared fixture on which Twitch actions are valid', () => {
    const mine = (list: unknown) => (list as Loose[]).filter(action => strictlyValid(action) !== null);
    expect(new Set(mine(fixture.valid).map(action => action.type))).toEqual(new Set(Object.keys(fields)));
    for (const action of mine(fixture.valid)) expect(strictlyValid(action), JSON.stringify(action)).toBe(true);
    expect(mine(fixture.invalid).length).toBeGreaterThan(20);
    for (const action of mine(fixture.invalid)) expect(strictlyValid(action), JSON.stringify(action)).toBe(false);
  });

  it('offers the twelve operations as steps with valid defaults and one Operation list', () => {
    const types = stepActionTypes.map(([type]) => type).filter(type => type.startsWith('twitch_'));
    expect(types.length).toBe(12);
    expect(Object.keys(twitchOperationLabels).sort()).toEqual([...types].sort());
    expect(Object.keys(twitchModeOpLabels)).toEqual(['toggle', 'on', 'off']);
    for (const type of types) expect(strictlyValid(defaultStepAction(type) as unknown as Loose), type).toBe(true);
    expect(defaultStepAction('twitch_followers_mode')).toEqual({ type: 'twitch_followers_mode', op: 'toggle', duration_minutes: 60 });
    expect(defaultStepAction('twitch_slow_mode')).toEqual({ type: 'twitch_slow_mode', op: 'toggle', duration_seconds: 30 });
    expect(defaultStepAction('twitch_play_ad')).toEqual({ type: 'twitch_play_ad', length_seconds: 30 });
    expect(defaultStepAction('twitch_set_stream_info')).toEqual({ type: 'twitch_set_stream_info', title: 'Stream title' });
  });

  it('switches operation, keeping the text fields both operations share', () => {
    expect(switchTwitchOperation({ type: 'twitch_chat_message', message: 'hi' }, 'twitch_clear_chat')).toEqual({ type: 'twitch_clear_chat' });
    expect(switchTwitchOperation({ type: 'twitch_set_stream_info', title: 'Late', category: 'Just Chatting' }, 'twitch_chat_message'))
      .toEqual({ type: 'twitch_chat_message', message: 'Hello chat' });
    expect(switchTwitchOperation({ type: 'twitch_create_stream_marker', description: 'boss' }, 'twitch_set_stream_info'))
      .toEqual({ type: 'twitch_set_stream_info', title: 'Stream title' });
    // The op and the durations are operation settings and reset.
    expect(switchTwitchOperation({ type: 'twitch_slow_mode', op: 'on', duration_seconds: 60 }, 'twitch_emote_mode'))
      .toEqual({ type: 'twitch_emote_mode', op: 'toggle' });
  });

  it('applies the Twitch text rules and labels the actions', () => {
    expect(twitchTextIssue('hello', maxTwitchMessageChars, 'empty')).toBeNull();
    expect(twitchTextIssue('', maxTwitchMessageChars, 'empty')).toBe('empty');
    expect(twitchTextIssue('x'.repeat(501), maxTwitchMessageChars, 'empty')).toContain('500');
    expect(twitchTextIssue('a\nb', maxTwitchMessageChars, 'empty')).toContain('control');
    expect(twitchTextIssue('a\u200bb', maxTwitchMessageChars, 'empty')).toContain('invisible');
    // The marker description may be empty (the service sends none then), unlike a chat message.
    expect(twitchMarkerIssue('')).toBeNull();
    expect(twitchMarkerIssue('x'.repeat(141))).toContain('140');
    expect(twitchCategoryIssue('Just Chatting')).toBeNull();
    expect(twitchCategoryIssue('')).not.toBeNull();
    expect(twitchCategoryIssue('x'.repeat(129))).toContain('128');
    expect(actionLabel({ type: 'twitch_chat_message', message: 'hello chat' })).toBe('Twitch chat message (10 characters)');
    expect(actionLabel({ type: 'twitch_slow_mode', op: 'on', duration_seconds: 30 })).toBe('Twitch slow mode: Turn on (30 s)');
    expect(actionLabel({ type: 'twitch_play_ad', length_seconds: 60 })).toBe('Twitch play ad (60 s)');
    expect(actionLabel({ type: 'twitch_set_stream_info', title: 'Late', category: 'Just Chatting' })).toBe('Twitch stream title “Late” in “Just Chatting”');
    expect(actionLabel({ type: 'twitch_open_last_clip' })).toBe('Twitch open last clip');
  });
});
