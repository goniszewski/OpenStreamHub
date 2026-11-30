import { isValidElement } from 'react';
import type { ReactElement, ReactNode } from 'react';
import { describe, expect, it } from 'vitest';
import { renderToStaticMarkup } from 'react-dom/server';
import { ActionFields, AppPicker, ObsCombo, ObsConnection, ObsFields, StreamlabsConnection, StreamlabsFields, TwitchConnection, TwitchFields } from './ActionFields';
import type { AppPickerState } from './ActionFields';
import type { Invoke } from './profile-session';
import { obsOperationLabels, streamlabsOperationLabels, twitchOperationLabels } from './action-model';
import type { ObsStepAction, StreamlabsStepAction } from './action-model';
import type { ObsCatalogView, ObsNameKind } from './obs-catalog';
import type { StreamlabsCatalogView } from './streamlabs-catalog';
import type { TwitchCatalogView } from './twitch-catalog';
import type { BindingAction, ObsNameList, StepAction } from './contracts';
import { VariablesContext } from './variables-context';
import { choicesOf, hasOption } from './select-markup';

const render = (action: BindingAction | null, fader = false, onSetUpObs: (() => void) | null = () => {}) =>
  renderToStaticMarkup(<ActionFields action={action} fader={fader} selectorKey="m4315:root:0:pressed:" onChange={() => {}} onSetUpObs={onSetUpObs ?? undefined} />);

function ids(markup: string) {
  return [...markup.matchAll(/ id="([^"]+)"/g)].map(match => match[1]);
}

// Every id is unique and every label points at an existing control.
function expectAccessible(markup: string) {
  const all = ids(markup);
  expect(new Set(all).size).toBe(all.length);
  for (const [, target] of markup.matchAll(/<label for="([^"]+)"/g)) expect(all).toContain(target);
}

// Direct element-tree helpers: ObsFields is hook-free, so tests call it as a function and
// invoke the handlers exactly as the browser would.
type AnyElement = ReactElement<{ [key: string]: unknown }>;

function elementsOf(node: ReactNode): AnyElement[] {
  if (!node || typeof node !== 'object') return [];
  if (Array.isArray(node)) return node.flatMap(elementsOf);
  if (isValidElement(node)) return [node as AnyElement, ...elementsOf((node.props as { children?: ReactNode }).children)];
  return [];
}

describe('action fields', () => {
  it('replaces the flat select with the picker trigger', () => {
    const key = render(null);
    expect(key).toContain('<label for="binding-action">Action</label>');
    expect(key).toMatch(/<button[^>]*id="binding-action"[^>]*aria-haspopup="dialog"[^>]*aria-expanded="false"/);
    expect(key).toContain('Choose an action');
    // The closed picker carries no catalogue; its entries are covered by the action-picker tests.
    expect(key).not.toContain('data-action-type=');
    expectAccessible(key);
    const fader = render(null, true);
    expect(fader).toMatch(/id="binding-action"[^>]*aria-haspopup="dialog"/);
    const bound = render({ type: 'volume_from_position' }, true);
    expect(bound).toContain('>Output volume follows position</span>');
    expect(bound).toContain('Each position change plans an absolute output volume');
    expect(bound).toContain('aria-expanded="false"');
  });

  it('keeps the historical top-level field ids', () => {
    expect(ids(render({ type: 'volume', delta: 5 }))).toContain('volume-delta');
    expect(ids(render({ type: 'launch_app', bundle_id: 'com.apple.finder' }))).toContain('app-bundle-id');
    expect(ids(render({ type: 'shortcut', key: 'c', modifiers: ['command'] }))).toContain('shortcut-key');
  });

  it('replaces the key selects with the capture field and the key chooser', () => {
    const markup = render({ type: 'shortcut', key: 'arrow_up', modifiers: [] });
    // The capture input shows the chord and offers pressing keys; the chooser sits beside it.
    expect(markup).toContain('>Up Arrow</span>');
    expect(markup).toContain('placeholder="Press keys…"');
    expect(markup).toMatch(/aria-haspopup="dialog"[^>]*aria-expanded="false"/);
    expect(markup).toContain('A chord holds at most 5 keys');
    // The manual key select and character input are gone.
    expect(ids(markup)).not.toContain('shortcut-key-kind');
    expectAccessible(markup);
    const media = render({ type: 'shortcut', key: 'play_pause', modifiers: [] });
    expect(media).toContain('Play/Pause media key');
    expect(media).toContain('cannot combine with modifiers');
    expectAccessible(media);
  });

  it('renders URL, text, media and system fields with inline problems', () => {
    const url = render({ type: 'open_url', url: 'file:///etc/passwd' });
    expect(url).toContain('aria-invalid="true"');
    expect(url).toContain('role="alert"');
    expectAccessible(url);
    const text = render({ type: 'text', text: 'hi', press_enter: true });
    expect(text).toContain('<textarea');
    expect(text).toContain('Press Return after pasting');
    expect(text).not.toContain('role="alert"');
    expectAccessible(text);
    const stop = render({ type: 'media', command: 'stop' });
    expect(stop).toContain('Apple Music');
    expect(stop).not.toContain('Preview only');
    expect(stop).toContain('does not start a player that is not running');
    expect(stop).not.toContain('never opens');
    expect(render({ type: 'media', command: 'play_pause' })).toContain('Accessibility');
    expect(render({ type: 'system', command: 'screenshot' })).toContain('Screen Recording');
  });

  it('renders the profile direction select without offering it as a multi-action step', () => {
    const markup = render({ type: 'profile', direction: 'previous' });
    expect(hasOption(markup, 'previous', 'Previous profile', true)).toBe(true);
    expect(markup).toContain('value="next"');
    expect(markup).toContain('pause until you confirm the new profile');
    expect(markup).toContain('Only runs started from this app switch');
    expect(markup).toContain('Learn more');
    expect(markup).toContain('>Switch profile</span>');
    expectAccessible(markup);
    const steps = render({ type: 'multi_action', actions: [{ type: 'toggle_mute' }, { type: 'toggle_mute' }] });
    expect(steps).not.toContain('>Switch profile</span>');
  });

  it('offers timers on keys and dials only, never on faders or as a multi-action step', () => {
    expect(render({ type: 'timer', seconds: 90 })).toContain('>Timer</span>');
    // Catalogue validity (faders, steps) is covered by the action-picker-model tests.
    const steps = render({ type: 'multi_action', actions: [{ type: 'toggle_mute' }, { type: 'toggle_mute' }] });
    expect(steps).not.toContain('>Timer</span>');
  });

  it('renders timer duration, optional label and the closed sound list', () => {
    const markup = render({ type: 'timer', seconds: 90 });
    expect(ids(markup)).toEqual(expect.arrayContaining(['timer-seconds', 'timer-label', 'timer-sound']));
    expect(markup).toMatch(/id="timer-seconds"[^>]*min="1"[^>]*max="86400"/);
    // Absent sound shows the service default.
    expect(hasOption(markup, 'glass', 'Glass', true)).toBe(true);
    expect(choicesOf(markup, 'timer-sound').filter(choice => /^(basso|blow|bottle|frog|funk|glass|hero|morse|ping|pop|purr|sosumi|submarine|tink|none)$/.test(choice.value))).toHaveLength(15);
    expect(markup).toContain('not shown on the key');
    expect(markup).toContain('pressing the same control again cancels it');
    expect(markup).not.toContain('role="alert"');
    expectAccessible(markup);
    const labelled = render({ type: 'timer', seconds: 5, label: 'Tea', sound: 'none' });
    expect(labelled).toContain('value="Tea"');
    expect(hasOption(labelled, 'none', 'No sound', true)).toBe(true);
    const bad = render({ type: 'timer', seconds: 5, label: ' padded' });
    expect(bad).toContain('aria-invalid="true"');
    expect(bad).toContain('id="timer-label-error"');
    expectAccessible(bad);
  });

  it('renders the terminal app, command and folder fields with accessible ids and the trust note', () => {
    const markup = render({ type: 'terminal_command', app: 'iterm2', command: 'codex', directory: '~/code' });
    expect(markup).toContain('>Open terminal and run</span>');
    expect(ids(markup)).toEqual(expect.arrayContaining(['terminal-app', 'terminal-command', 'terminal-directory']));
    expect(choicesOf(markup, 'terminal-app').map(choice => choice.value)).toEqual(['terminal', 'iterm2']);
    expect(hasOption(markup, 'iterm2', 'iTerm2', true)).toBe(true);
    expect(markup).toContain('value="codex"');
    expect(markup).toContain('value="~/code"');
    expect(markup).toContain('only bind commands you trust');
    expect(markup).toContain('runs as a dry run until you review it');
    expect(markup).not.toContain('role="alert"');
    expectAccessible(markup);
    const bad = render({ type: 'terminal_command', app: 'terminal', command: '', directory: 'relative' });
    expect(bad).toContain('id="terminal-command-error"');
    expect(bad).toContain('id="terminal-directory-error"');
    expectAccessible(bad);
  });

  it('renders ordered multi-action steps with unique ids and bounded add/remove', () => {
    const steps: StepAction[] = [{ type: 'volume', delta: 5 }, { type: 'shortcut', key: 'tab', modifiers: ['command'] }];
    const two = render({ type: 'multi_action', actions: steps });
    expectAccessible(two);
    expect(ids(two)).toEqual(expect.arrayContaining(['step-1-action', 'step-1-volume-delta', 'step-2-action', 'step-2-shortcut-key']));
    // Each step shows its action on its own picker trigger.
    expect(two).toContain('>Change output volume</span>');
    expect(two).toContain('>Keyboard shortcut</span>');
    expect(two.match(/aria-label="Remove step \d"/g)).toHaveLength(2);
    expect(two).toMatch(/<button[^>]*disabled=""[^>]*aria-label="Remove step 1"/);
    const eight = render({ type: 'multi_action', actions: Array.from({ length: 8 }, () => ({ type: 'toggle_mute' as const })) });
    expect(eight).toMatch(/<button[^>]*disabled=""[^>]*>.*Add step<\/button>/);
    expect(eight).not.toMatch(/<button[^>]*disabled=""[^>]*aria-label="Remove step 1"/);
  });
});

describe('obs fields', () => {
  it('edits every operation from one editor with an Operation select and one connection status', () => {
    const markup = render({ type: 'obs_scene', scene: 'Live' });
    expect(markup).toContain('<label for="obs-operation">Operation</label>');
    expect(hasOption(markup, 'obs_scene', 'Scene', true)).toBe(true);
    expect(markup).toContain('<label for="obs-scene">OBS scene name</label>');
    expect(markup).toContain('value="Live"');
    expect(markup).toContain('>OBS</span>');
    expect(markup).not.toContain('Switch OBS scene');
    // One connection status per editor, with the Set up link to Settings.
    expect(markup.match(/WebSocket server on/g)).toHaveLength(1);
    expect(markup.match(/Set up in Settings/g)).toHaveLength(1);
    expect(markup).not.toContain('OBS turned on in Settings');
    // Without a handler the button is not rendered; the status text stays.
    const bare = render({ type: 'obs_scene', scene: 'Live' }, false, null);
    expect(bare).toContain('WebSocket server on');
    expect(bare).not.toContain('Set up in Settings');
    expect((bare.match(/obs-setup/g) ?? []).length).toBe(0);
    expectAccessible(markup);
    const blank = render({ type: 'obs_scene', scene: ' ' });
    expect(blank).toContain('aria-invalid="true"');
    expect(blank).toContain('role="alert"');
    expectAccessible(blank);
  });

  it('offers the nine operations in the Operation select', () => {
    const markup = render({ type: 'obs_transition' });
    for (const [type, label] of Object.entries(obsOperationLabels)) expect(hasOption(markup, type, label)).toBe(true);
    expect(hasOption(markup, 'obs_transition', 'Studio transition', true)).toBe(true);
    // The transition has no parameters of its own, only the shared status.
    expect(ids(markup)).toEqual(expect.arrayContaining(['obs-operation']));
    expect(markup).toContain('studio-mode transition');
    expectAccessible(markup);
  });

  it('keeps the historical parameter fields of every operation', () => {
    const camera = render({ type: 'obs_virtual_camera', op: 'start' });
    expect(camera).toContain('<label for="obs-virtual-camera-op">Action</label>');
    expect(hasOption(camera, 'start', 'Start', true)).toBe(true);
    expect(camera).not.toContain('value="save"');
    const buffer = render({ type: 'obs_replay_buffer', op: 'save' });
    expect(buffer).toContain('<label for="obs-replay-buffer-op">Action</label>');
    expect(hasOption(buffer, 'save', 'Save the last seconds', true)).toBe(true);
    expect(hasOption(render({ type: 'obs_studio_mode', op: 'on' }), 'on', 'Turn on', true)).toBe(true);
    expect(ids(render({ type: 'obs_filter', source: 'Webcam', filter: 'Blur', op: 'toggle' })))
      .toEqual(expect.arrayContaining(['obs-filter-source', 'obs-filter-name', 'obs-filter-op']));
    expect(ids(render({ type: 'obs_source_visibility', scene: 'Live', source: 'Cam', op: 'off' })))
      .toEqual(expect.arrayContaining(['obs-visibility-scene', 'obs-visibility-source', 'obs-visibility-op']));
    const collection = render({ type: 'obs_scene_collection', name: 'Show' });
    expect(collection).toContain('<label for="obs-reload-name">OBS scene collection name</label>');
    expect(render({ type: 'obs_profile', name: 'P' })).toContain('>OBS profile name</label>');
    expectAccessible(camera);
    expectAccessible(buffer);
    expectAccessible(collection);
  });

  it('is offered as a multi-action step with prefixed ids and one status for the whole editor', () => {
    const markup = render({ type: 'multi_action', actions: [
      { type: 'obs_scene', scene: 'Live' }, { type: 'obs_replay_buffer', op: 'save' },
    ] });
    expect(ids(markup)).toEqual(expect.arrayContaining(['step-1-obs-operation', 'step-1-obs-scene', 'step-2-obs-operation', 'step-2-obs-replay-buffer-op']));
    expect(markup).toContain('>OBS</span>');
    expect((markup.match(/Set up in Settings/g) ?? []).length).toBe(1);
    expect((markup.match(/obs-connection/g) ?? []).length).toBe(1);
    expectAccessible(markup);
    const named = render({ type: 'multi_action', actions: [
      { type: 'obs_profile', name: 'A' }, { type: 'obs_filter', source: 'A', filter: 'B', op: 'off' },
    ] });
    expect(ids(named)).toEqual(expect.arrayContaining(['step-1-obs-reload-name', 'step-2-obs-filter-source', 'step-2-obs-filter-name', 'step-2-obs-filter-op']));
    expectAccessible(named);
  });

  it('keeps the per-operation behaviour notes without the repeated connection story', () => {
    expect(render({ type: 'obs_replay_buffer', op: 'save' })).toContain('Saving needs the buffer to be running');
    expect(render({ type: 'obs_virtual_camera', op: 'toggle' })).toContain('OBS refuses Start on a running output');
    expect(render({ type: 'obs_scene_collection', name: 'Show' })).toContain('reloads');
    expect(render({ type: 'obs_scene_collection', name: 'Show' })).toContain('put it last');
    const blankProfile = render({ type: 'obs_profile', name: ' ' });
    expect(blankProfile).toContain('Enter the OBS profile name');
    const filter = render({ type: 'obs_filter', source: 'Webcam', filter: 'Blur', op: 'toggle' });
    expect(filter).toContain('matched exactly');
    expect(filter).toContain('Toggle follows OBS');
    expect(filter).not.toContain('role="alert"');
    const blank = render({ type: 'obs_filter', source: 'Webcam', filter: ' ', op: 'toggle' });
    expect(blank).toContain('OBS filter name');
    expect(blank).toContain('role="alert"');
  });

  it('edits scene and source for visibility', () => {
    const markup = render({ type: 'obs_source_visibility', scene: 'Live', source: '', op: 'off' });
    expect(markup).toContain('for="obs-visibility-scene">Scene name</label>');
    expect(markup).toContain('for="obs-visibility-source">Source name</label>');
    expect(markup).toContain('OBS source name');
    expectAccessible(markup);
  });

  it('switches operation from the Operation select, keeping the names both share', () => {
    const treeOf = (action: ObsStepAction, prefix = '') => {
      const result: { changed?: StepAction; field?: string; setUp?: boolean } = {};
      const tree = ObsFields({
        action, prefix,
        onChange: (changed, field) => { result.changed = changed; result.field = field; },
        onSetUpObs: () => { result.setUp = true; },
      }) as AnyElement;
      return { result, tree };
    };
    const selectOperation = (tree: AnyElement, next: string) => {
      const select = elementsOf(tree).find(element => element.props.id === 'obs-operation');
      expect(select, 'Operation select').toBeTruthy();
      (select!.props as { onChange(event: { target: { value: string } }): void }).onChange({ target: { value: next } });
    };

    const scene = treeOf({ type: 'obs_scene', scene: 'Live' });
    selectOperation(scene.tree, 'obs_source_visibility');
    expect(scene.result).toEqual({ changed: { type: 'obs_source_visibility', scene: 'Live', source: 'Source', op: 'toggle' }, field: 'obs-operation' });
    // Operation settings reset; names unrelated to the new operation are dropped.
    const filter = treeOf({ type: 'obs_filter', source: 'Cam', filter: 'Blur', op: 'off' });
    selectOperation(filter.tree, 'obs_scene');
    expect(filter.result).toEqual({ changed: { type: 'obs_scene', scene: 'Scene' }, field: 'obs-operation' });
    const profile = treeOf({ type: 'obs_profile', name: 'Streaming' });
    selectOperation(profile.tree, 'obs_scene_collection');
    expect(profile.result).toEqual({ changed: { type: 'obs_scene_collection', name: 'Streaming' }, field: 'obs-operation' });

    // The connection status shows in the standalone editor and once per multi-action,
    // never per step; the Set up button renders only with a handler.
    const setUp = render({ type: 'obs_transition' });
    expect(setUp).toContain('class="obs-setup"');
    const inStep = renderToStaticMarkup(ObsFields({ action: { type: 'obs_transition' }, prefix: 'step-1-', onChange: () => {}, onSetUpObs: () => {} }));
    expect(inStep).not.toContain('WebSocket server on');
    expect(inStep).not.toContain('class="obs-setup"');

    let setUpSpied = false;
    const connection = ObsConnection({ onSetUpObs: () => { setUpSpied = true; } }) as AnyElement;
    const button = elementsOf(connection).find(element => element.type === 'button' && element.props.className === 'obs-setup');
    expect(button, 'Set up button').toBeTruthy();
    (button!.props as { onClick(): void }).onClick();
    expect(setUpSpied).toBe(true);
    const bare = ObsConnection({}) as AnyElement;
    expect(elementsOf(bare).some(element => element.type === 'button')).toBe(false);
    expect(renderToStaticMarkup(bare)).not.toContain('Set up in Settings');
  });
});

describe('twitch fields', () => {
  it('edits the message with a counter, inline checks and one connection note', () => {
    const markup = render({ type: 'twitch_chat_message', message: 'Be right back!' });
    expectAccessible(markup);
    expect(markup).toContain('<label for="twitch-message">Chat message</label>');
    expect(markup).toContain('value="Be right back!"');
    expect(markup).toContain('14/500 characters');
    expect(markup).toContain('your own channel');
    expect(markup).not.toContain('role="alert"');
    expect(markup.match(/api\.twitch\.tv/g)).toHaveLength(1);
    expect(markup.match(/Set up in Settings/g)).toHaveLength(1);
    for (const [message, problem] of [[' padded', 'start or end'], ['two\nlines', 'one line'], ['', 'Enter the message'], ['x'.repeat(501), '500 characters']] as const) {
      const invalid = render({ type: 'twitch_chat_message', message });
      expect(invalid).toContain('aria-invalid="true"');
      expect(invalid).toContain(problem);
    }
  });
  it('shows the note once for a sequence with Twitch steps', () => {
    const markup = render({ type: 'multi_action', actions: [{ type: 'twitch_chat_message', message: 'one' }, { type: 'twitch_chat_message', message: 'two' }] });
    expectAccessible(markup);
    expect(markup).toContain('for="step-1-twitch-message"');
    expect(markup).toContain('for="step-2-twitch-message"');
    expect(markup.match(/api\.twitch\.tv/g)).toHaveLength(1);
  });
});

describe('streamlabs fields', () => {
  it('edits every operation from one editor with an Operation select, plain name fields and one status', () => {
    const markup = render({ type: 'streamlabs_scene', scene: 'Live' });
    expect(markup).toContain('<label for="streamlabs-operation">Operation</label>');
    expect(hasOption(markup, 'streamlabs_scene', 'Scene', true)).toBe(true);
    expect(markup).toContain('<label for="streamlabs-scene">Streamlabs scene name</label>');
    expect(markup).toContain('value="Live"');
    expect(markup).toContain('>Streamlabs</span>');
    // An empty collection means the active one: no error.
    expect(markup).toContain('<label class="spaced-label" for="streamlabs-scene-collection">Scene collection (optional)</label>');
    expect(markup).not.toContain('role="alert"');
    // OBS's lists never feed the Streamlabs fields: plain inputs without Streamlabs' own.
    expect(renderToStaticMarkup(ActionFields({ action: { type: 'streamlabs_scene', scene: 'Live' }, fader: false, selectorKey: 'k', onChange: () => {}, catalog: catalogView() })))
      .not.toMatch(/<input[^>]*role="combobox"/);
    expect(markup.match(/Remote Control on/g)).toHaveLength(1);
    expect(markup.match(/Set up in Settings/g)).toHaveLength(1);
    expect(markup).not.toContain('WebSocket server on');
    expect(render({ type: 'streamlabs_scene', scene: 'Live' }, false, null)).not.toContain('Set up in Settings');
    expectAccessible(markup);
    const blank = render({ type: 'streamlabs_scene', scene: 'Live', collection: ' ' });
    expect(blank).toContain('Enter the Streamlabs scene collection name');
    expect(blank).toContain('aria-invalid="true"');
    expectAccessible(blank);
  });

  it('offers the seven operations and their own fields', () => {
    const markup = render({ type: 'streamlabs_transition' });
    for (const [type, label] of Object.entries(streamlabsOperationLabels)) expect(hasOption(markup, type, label)).toBe(true);
    expect(markup).toContain('studio-mode transition');
    expect(render({ type: 'streamlabs_record' })).toContain('stops it when it runs');
    expect(render({ type: 'streamlabs_studio_mode' })).toContain('studio mode on when it is off');
    const stream = render({ type: 'streamlabs_stream', confirm: 'press_twice' });
    expect(stream).toMatch(/<input type="checkbox" checked=""\/>Press twice to confirm/);
    expect(stream).toContain('press it again within 3 seconds');
    expect(render({ type: 'streamlabs_stream' })).toContain('one press does this at once');
    const visibility = render({ type: 'streamlabs_source_visibility', scene: 'Live', source: '', op: 'hide' });
    expect(ids(visibility)).toEqual(expect.arrayContaining(['streamlabs-visibility-scene', 'streamlabs-visibility-source', 'streamlabs-visibility-op']));
    expect(hasOption(visibility, 'hide', 'Hide', true)).toBe(true);
    expect(visibility).toContain('Enter the Streamlabs source name');
    expectAccessible(visibility);
    const set = render({ type: 'streamlabs_audio', source: 'Mic', op: { set: 40 } });
    expect(hasOption(set, 'set', 'Set the level', true)).toBe(true);
    expect(set).toMatch(/id="streamlabs-audio-set"[^>]*min="0"[^>]*max="100"/);
    expect(set).toContain('not decibels');
    expectAccessible(set);
    const adjust = render({ type: 'streamlabs_audio', source: 'Mic', op: { adjust: -5 } });
    expect(adjust).toMatch(/id="streamlabs-audio-adjust"[^>]*min="-100"[^>]*max="100"/);
    expect(ids(adjust)).not.toContain('streamlabs-audio-set');
    const mute = render({ type: 'streamlabs_audio', source: 'Mic', op: { mute: 'unmute' } });
    expect(hasOption(mute, 'unmute', 'Unmute', true)).toBe(true);
    expectAccessible(mute);
  });

  it('shows one status per editor next to the OBS one in a multi-action or if / else', () => {
    const markup = render({ type: 'multi_action', actions: [
      { type: 'streamlabs_scene', scene: 'Live' }, { type: 'streamlabs_audio', source: 'Mic', op: { mute: 'mute' } }, { type: 'obs_transition' },
    ] });
    expect(ids(markup)).toEqual(expect.arrayContaining(['step-1-streamlabs-operation', 'step-1-streamlabs-scene', 'step-2-streamlabs-audio-source', 'step-2-streamlabs-audio-mute', 'step-3-obs-operation']));
    expect(markup.match(/Remote Control on/g)).toHaveLength(1);
    expect(markup.match(/WebSocket server on/g)).toHaveLength(1);
    expectAccessible(markup);
    const flow = render({ type: 'conditional', when: { output_muted: true }, then: [{ type: 'streamlabs_record' }] });
    expect(flow.match(/Remote Control on/g)).toHaveLength(1);
    expect(flow).not.toContain('WebSocket server on');
    expect(render({ type: 'multi_action', actions: [{ type: 'toggle_mute' }, { type: 'toggle_mute' }] })).not.toContain('Remote Control on');
  });

  it('switches operation and writes each field in the service shape', () => {
    const run = (action: StreamlabsStepAction, id: string, value: string | boolean) => {
      const result: { changed?: StepAction; field?: string } = {};
      const tree = StreamlabsFields({ action, prefix: '', onChange: (changed, field) => { result.changed = changed; result.field = field; } }) as AnyElement;
      const element = elementsOf(tree).find(item => item.props.id === id)
        ?? elementsOf(tree).find(item => item.type === 'input' && item.props.type === 'checkbox');
      expect(element, id).toBeTruthy();
      const handler = (element!.props.onChange ?? element!.props.onCommit) as (value: unknown) => void;
      handler(typeof value === 'boolean' ? { target: { checked: value } } : { target: { value } });
      return result;
    };
    expect(run({ type: 'streamlabs_scene', scene: 'Live' }, 'streamlabs-operation', 'streamlabs_source_visibility'))
      .toEqual({ changed: { type: 'streamlabs_source_visibility', scene: 'Live', source: 'Source', op: 'toggle' }, field: 'streamlabs-operation' });
    expect(run({ type: 'streamlabs_stream' }, 'checkbox', true).changed).toEqual({ type: 'streamlabs_stream', confirm: 'press_twice' });
    expect(run({ type: 'streamlabs_stream', confirm: 'press_twice' }, 'checkbox', false).changed).toEqual({ type: 'streamlabs_stream' });
    expect(run({ type: 'streamlabs_audio', source: 'Mic', op: { mute: 'toggle' } }, 'streamlabs-audio-mode', 'adjust').changed)
      .toEqual({ type: 'streamlabs_audio', source: 'Mic', op: { adjust: 5 } });
    expect(run({ type: 'streamlabs_audio', source: 'Mic', op: { mute: 'toggle' } }, 'streamlabs-audio-mute', 'mute').changed)
      .toEqual({ type: 'streamlabs_audio', source: 'Mic', op: { mute: 'mute' } });
    expect(run({ type: 'streamlabs_source_visibility', scene: 'Live', source: 'Cam', op: 'toggle' }, 'streamlabs-visibility-op', 'show').changed)
      .toEqual({ type: 'streamlabs_source_visibility', scene: 'Live', source: 'Cam', op: 'show' });
    // The collection row takes the typed name; an empty one omits the key (never "" or null).
    const collectionOf = (action: StreamlabsStepAction, typed: string) => {
      let changed: StepAction | undefined;
      const tree = StreamlabsFields({ action, prefix: '', onChange: next => { changed = next; } }) as AnyElement;
      const row = elementsOf(tree).find(item => item.props.id === 'streamlabs-scene-collection');
      (row!.props as { onChange(name: string): void }).onChange(typed);
      return changed;
    };
    expect(collectionOf({ type: 'streamlabs_scene', scene: 'Live' }, 'Podcast')).toEqual({ type: 'streamlabs_scene', scene: 'Live', collection: 'Podcast' });
    expect(collectionOf({ type: 'streamlabs_scene', scene: 'Live', collection: 'Podcast' }, '')).toEqual({ type: 'streamlabs_scene', scene: 'Live' });
  });
});

// The catalog view ObsNameField-based tests use: scenes plus one per-name list, and spies for
// refresh and on-demand fetches (the real view comes from useObsCatalog with the store).
function catalogView(overrides?: Partial<ObsCatalogView>): ObsCatalogView {
  return {
    desktop: true, status: 'ready', error: null, lists: {}, connection: null,
    names: { scenes: ['Games', 'Live'], sources: ['Cam', 'Mic'], scene_collections: ['Show'], profiles: ['Streaming'] },
    refresh: () => {}, list: () => null, requestNames: () => {},
    ...overrides,
  };
}

describe('obs name listings', () => {
  const renderAction = (action: BindingAction | null, catalog?: ObsCatalogView) =>
    renderToStaticMarkup(ActionFields({
      action, fader: false, selectorKey: 'm4315:root:0:pressed:', onChange: () => {}, onSetUpObs: () => {}, catalog,
    }));

  it('shows the connection chip in the editor only once a state is known', () => {
    const action: BindingAction = { type: 'obs_scene', scene: 'Live' };
    expect(renderAction(action, catalogView())).not.toContain('obs-chip');
    const down = renderAction(action, catalogView({ status: 'failed', error: 'could not connect', connection: { state: 'not_running', message: 'OBS is not running.' } }));
    expect(down).toContain('obs-chip-not_running" title="OBS is not running.">Not running</span>');
    expect(down).toContain('could not connect');
    expect(renderAction(action, catalogView({ connection: { state: 'connected', message: 'Connected to OBS.' } }))).toContain('>Connected</span>');
  });

  it('turns the OBS name fields into comboboxes only while the list is there', () => {
    const plain = renderAction({ type: 'obs_scene', scene: 'Live' });
    expect(plain).not.toMatch(/<input[^>]*role="combobox"/);
    expect(plain).not.toContain('Refresh from OBS');
    expectAccessible(plain);
    const withCatalog = renderAction({ type: 'obs_scene', scene: 'Live' }, catalogView());
    expect(withCatalog).toMatch(/id="obs-scene"[^>]*role="combobox"[^>]*aria-expanded="false"/);
    expect(withCatalog).toMatch(/aria-autocomplete="list"/);
    expect(withCatalog).toContain('Refresh from OBS');
    expectAccessible(withCatalog);
    // While listing, the fields stay comboboxes (their popups say so) and the press is off;
    // a failed listing leaves plain inputs, says why, and keeps the Refresh press.
    expect(renderAction({ type: 'obs_scene', scene: 'Live' }, catalogView({ status: 'loading', names: null }))).toMatch(/<input[^>]*role="combobox"/);
    const failed = renderAction({ type: 'obs_scene', scene: 'Live' }, catalogView({ status: 'failed', names: null, error: 'OBS at 127.0.0.1:4455: could not connect' }));
    expect(failed).not.toMatch(/<input[^>]*role="combobox"/);
    expect(failed).toContain('could not connect');
    expect(failed).not.toMatch(/disabled=""[^>]*>.*Refresh from OBS/);
    expectAccessible(failed);
  });

  it('warns when the exact saved name is not in the OBS list, and stays quiet when it is', () => {
    const missing = renderAction({ type: 'obs_scene', scene: 'Liev' }, catalogView());
    expect(missing).toContain('OBS does not list this scene right now. Refresh the OBS lists, or check the exact spelling.');
    expect(missing).toMatch(/aria-describedby="obs-scene-warning"/);
    expect(missing).not.toMatch(/aria-invalid="true"[^>]*aria-describedby="obs-scene-warning"/);
    expectAccessible(missing);
    const exact = renderAction({ type: 'obs_scene', scene: 'Live' }, catalogView());
    expect(exact).not.toContain('field-warning');
    // Other operations check their own lists, including scene collection and profile.
    expect(renderAction({ type: 'obs_profile', name: 'Ghost' }, catalogView()))
      .toContain('OBS does not list this profile right now.');
    expect(renderAction({ type: 'obs_scene_collection', name: 'Ghost' }, catalogView()))
      .toContain('OBS does not list this scene collection right now.');
    // A name rule error still wins over the live cross-check.
    const blank = renderAction({ type: 'obs_scene', scene: ' ' }, catalogView());
    expect(blank).not.toContain('field-warning');
    expect(blank).toContain('role="alert"');
  });

  it('offers a filter its source inputs plus scenes, and fetches filters per source on open', () => {
    const requested: [ObsNameKind, string][] = [];
    const view = catalogView({
      list: (kind, name) => kind === 'filters' && name === 'Cam' ? { status: 'ready', names: ['Blur'] } : null,
      requestNames: (kind, name) => requested.push([kind, name]),
    });
    const markup = renderAction({ type: 'obs_filter', source: 'Cam', filter: 'Blur', op: 'toggle' }, view);
    expect(markup).toMatch(/id="obs-filter-source"[^>]*role="combobox"/);
    expect(markup).toMatch(/id="obs-filter-name"[^>]*role="combobox"/);
    expect(markup).not.toContain('field-warning');
    // An unknown source says so; the filter of a known source stays quiet.
    const unknown = renderAction({ type: 'obs_filter', source: 'Ghost', filter: 'Blur', op: 'toggle' }, view);
    expect(unknown).toContain('OBS does not list this source right now.');
    expect(unknown).not.toContain('OBS does not list this filter');
    expectAccessible(unknown);
    // A visibility source is checked against the items of its scene, fetched on open.
    const inScene = catalogView({
      list: (kind, name) => kind === 'sceneSources' && name === 'Live' ? { status: 'ready', names: ['Cam'] } : null,
      requestNames: (kind, name) => requested.push([kind, name]),
    });
    const visibility = renderAction({ type: 'obs_source_visibility', scene: 'Live', source: 'Ghost', op: 'off' }, inScene);
    expect(visibility).toContain('OBS does not list this source right now.');
    const fine = renderAction({ type: 'obs_source_visibility', scene: 'Live', source: 'Cam', op: 'off' }, inScene);
    expect(fine).not.toContain('field-warning');
    expectAccessible(visibility);
  });

  it('shows one Refresh row per editor and refreshes on press', () => {
    let refreshed = false;
    const single = renderToStaticMarkup(ActionFields({
      action: { type: 'obs_scene', scene: 'Live' }, fader: false, selectorKey: 'k', onChange: () => {}, onSetUpObs: () => {},
      catalog: catalogView({ refresh: () => { refreshed = true; } }),
    }));
    expect((single.match(/Refresh from OBS/g) ?? []).length).toBe(1);
    expect(single).not.toMatch(/disabled=""[^>]*>.*Refresh from OBS/);
    const tree = ObsConnection({ onSetUpObs: () => {}, catalog: catalogView({ refresh: () => { refreshed = true; } }) }) as AnyElement;
    const refresh = elementsOf(tree).find(element => element.type === 'button' && String(element.props.className).includes('button compact'));
    expect(refresh, 'Refresh button').toBeTruthy();
    (refresh!.props as { onClick(): void }).onClick();
    expect(refreshed).toBe(true);
    // While listing, the press is off.
    const loading = ObsConnection({ catalog: catalogView({ status: 'loading', names: null }) }) as AnyElement;
    expect(renderToStaticMarkup(loading)).toMatch(/<button[^>]*disabled=""[^>]*>.*Listing…<\/button>/);
    // The browser preview (desktop false, nothing fetched) shows nothing new.
    const preview = ObsConnection({ catalog: { ...catalogView(), desktop: false, status: 'idle', names: null } }) as AnyElement;
    expect(renderToStaticMarkup(preview)).not.toContain('Refresh from OBS');
    const inStep = renderToStaticMarkup(ActionFields({
      action: { type: 'multi_action', actions: [{ type: 'obs_scene', scene: 'Live' }, { type: 'obs_transition' }] },
      fader: false, selectorKey: 'k', onChange: () => {}, onSetUpObs: () => {}, catalog: catalogView(),
    }));
    expect((inStep.match(/Refresh from OBS/g) ?? []).length).toBe(1);
    expectAccessible(inStep);
  });
});

// The Streamlabs listings a view holds in tests (the real one comes from useStreamlabsCatalog).
function streamlabsView(overrides?: Partial<StreamlabsCatalogView>): StreamlabsCatalogView {
  return {
    desktop: true, status: 'ready', error: null, lists: {}, connection: null,
    names: { scenes: ['Be right back', 'Live'], scene_collections: ['Main', 'Podcast'], active_collection: 'Main', audio_sources: ['Desktop Audio', 'Mic'] },
    refresh: () => {}, list: () => null, requestNames: () => {},
    ...overrides,
  };
}

describe('streamlabs name listings', () => {
  const renderAction = (action: BindingAction, streamlabs?: StreamlabsCatalogView) =>
    renderToStaticMarkup(ActionFields({ action, fader: false, selectorKey: 'k', onChange: () => {}, onSetUpObs: () => {}, streamlabs }));

  it('turns every Streamlabs name field into a combobox while its list is there, and says what Streamlabs does not list', () => {
    const scene = renderAction({ type: 'streamlabs_scene', scene: 'Live' }, streamlabsView());
    expect(scene).toMatch(/id="streamlabs-scene"[^>]*role="combobox"/);
    expect(scene).toMatch(/id="streamlabs-scene-collection"[^>]*role="combobox"/);
    expect(scene).not.toContain('field-warning');
    expectAccessible(scene);
    const missing = renderAction({ type: 'streamlabs_scene', scene: 'Liev', collection: 'Ghost' }, streamlabsView());
    expect(missing).toContain('Streamlabs does not list this scene collection right now. Refresh the Streamlabs lists, or check the exact spelling.');
    // A collection other than the active one: its scenes are not listed, so no scene warning.
    expect(missing).not.toContain('Streamlabs does not list this scene right now');
    expect(missing).not.toMatch(/id="streamlabs-scene"[^>]*role="combobox"/);
    expect(renderAction({ type: 'streamlabs_scene', scene: 'Liev', collection: 'Main' }, streamlabsView()))
      .toContain('Streamlabs does not list this scene right now.');
    const audio = renderAction({ type: 'streamlabs_audio', source: 'Mice', op: { mute: 'toggle' } }, streamlabsView());
    expect(audio).toMatch(/id="streamlabs-audio-source"[^>]*role="combobox"/);
    expect(audio).toContain('Streamlabs does not list this audio source right now.');
    expect(audio).not.toContain('OBS does not list');
    // Without a list (none yet, or it failed) the fields are exactly the plain inputs; typing always works.
    for (const view of [undefined, streamlabsView({ status: 'failed', names: null, error: 'Streamlabs is off in OpenStreamHub Settings' })]) {
      const plain = renderAction({ type: 'streamlabs_audio', source: 'Mic', op: { set: 40 } }, view);
      expect(plain).not.toMatch(/<input[^>]*role="combobox"/);
      expect(plain).toContain('value="Mic"');
    }
  });

  it('checks a visibility source against the items of its scene, fetched when the choices open', () => {
    const requested: string[] = [];
    const view = streamlabsView({
      list: (kind, name) => kind === 'sceneSources' && name === 'Live' ? { status: 'ready', names: ['Camera', 'Overlays'] } : null,
      requestNames: (kind, name) => requested.push(`${kind}:${name}`),
    });
    const ghost = renderAction({ type: 'streamlabs_source_visibility', scene: 'Live', source: 'Ghost', op: 'toggle' }, view);
    expect(ghost).toMatch(/id="streamlabs-visibility-scene"[^>]*role="combobox"/);
    expect(ghost).toMatch(/id="streamlabs-visibility-source"[^>]*role="combobox"/);
    expect(ghost).toContain('Streamlabs does not list this source right now.');
    expectAccessible(ghost);
    expect(renderAction({ type: 'streamlabs_source_visibility', scene: 'Live', source: 'Overlays', op: 'toggle' }, view)).not.toContain('field-warning');
    // Another scene's items were never fetched: a plain field until its choices open.
    expect(renderAction({ type: 'streamlabs_source_visibility', scene: 'Be right back', source: 'Ghost', op: 'toggle' }, view))
      .not.toMatch(/id="streamlabs-visibility-source"[^>]*role="combobox"/);
    const tree = StreamlabsFields({ action: { type: 'streamlabs_source_visibility', scene: 'Live', source: 'Cam', op: 'show' }, prefix: '', onChange: () => {}, catalog: view }) as AnyElement;
    const row = elementsOf(tree).find(item => item.props.id === 'streamlabs-visibility-source');
    (row!.props as { onOpenList(): void }).onOpenList();
    expect(requested).toEqual(['sceneSources:Live']);
  });

  it('shows one Refresh row per editor with the Streamlabs state and a quiet note when the names could not be loaded', () => {
    let refreshed = false;
    const tree = StreamlabsConnection({ onSetUp: () => {}, catalog: streamlabsView({ refresh: () => { refreshed = true; } }) }) as AnyElement;
    const refresh = elementsOf(tree).find(element => element.type === 'button' && String(element.props.className).includes('button compact'));
    (refresh!.props as { onClick(): void }).onClick();
    expect(refreshed).toBe(true);
    expect(renderToStaticMarkup(tree)).toContain('Refresh from Streamlabs');
    const failed = renderToStaticMarkup(StreamlabsConnection({ catalog: streamlabsView({
      status: 'failed', names: null, error: 'Streamlabs has no API token in OpenStreamHub Settings', connection: { state: 'token_needed', message: 'Streamlabs asks for an API token.' },
    }) }) as AnyElement);
    expect(failed).toContain('obs-chip-token_needed" title="Streamlabs asks for an API token.">Token needed</span>');
    expect(failed).toContain('Could not load the Streamlabs names; typed names still work. Streamlabs has no API token in OpenStreamHub Settings');
    expect(failed).not.toContain('role="alert"');
    expect(failed).not.toContain('obs-catalog-error');
    expect(renderToStaticMarkup(StreamlabsConnection({ catalog: streamlabsView({ status: 'loading', names: null }) }) as AnyElement))
      .toMatch(/<button[^>]*disabled=""[^>]*>.*Listing…<\/button>/);
    // The browser preview and the bare note show no Refresh row.
    expect(renderToStaticMarkup(StreamlabsConnection({ catalog: { ...streamlabsView(), desktop: false, status: 'idle', names: null } }) as AnyElement)).not.toContain('Refresh from Streamlabs');
    expect(renderToStaticMarkup(StreamlabsConnection({}) as AnyElement)).not.toContain('Refresh from Streamlabs');
    const steps = renderAction({ type: 'multi_action', actions: [{ type: 'streamlabs_scene', scene: 'Live' }, { type: 'streamlabs_audio', source: 'Mic', op: { mute: 'mute' } }] }, streamlabsView());
    expect(steps.match(/Refresh from Streamlabs/g)).toHaveLength(1);
    expect(steps).toMatch(/id="step-1-streamlabs-scene"[^>]*role="combobox"/);
    expect(steps).toMatch(/id="step-2-streamlabs-audio-source"[^>]*role="combobox"/);
    expectAccessible(steps);
    const flow = renderAction({ type: 'conditional', when: { output_muted: true }, then: [{ type: 'streamlabs_scene', scene: 'Live' }] }, streamlabsView());
    expect(flow.match(/Refresh from Streamlabs/g)).toHaveLength(1);
    expect(flow).toMatch(/streamlabs-scene"[^>]*role="combobox"/);
  });

  it('names Streamlabs in the open choices', () => {
    const markup = renderToStaticMarkup(ObsCombo({
      id: 'x', value: '', entry: { status: 'loading' }, open: true, onOpenChange: () => {}, active: 0, onActiveChange: () => {},
      onType: () => {}, onPick: () => {}, service: 'Streamlabs',
    }));
    expect(markup).toContain('aria-label="Names Streamlabs currently lists"');
    expect(markup).toContain('Looking up Streamlabs…');
  });
});

describe('obs combo', () => {
  const ready: ObsNameList = { status: 'ready', names: ['Cam', 'cam 2', 'Games', 'Live', 'Mic', 'Title “2”'] };
  type ComboResult = { typed?: string; picked?: string; opened?: boolean; active?: number; requested?: boolean };
  const comboOf = (overrides: { value?: string; entry?: ObsNameList | null; open?: boolean; active?: number } = {}, onOpenList?: () => void) => {
    const result: ComboResult = {};
    const tree = ObsCombo({
      id: 'obs-scene', value: overrides.value ?? '', entry: 'entry' in overrides ? overrides.entry! : ready,
      open: overrides.open ?? false, onOpenChange: open => { result.opened = open; },
      active: overrides.active ?? 0, onActiveChange: at => { result.active = at; },
      onType: value => { result.typed = value; }, onPick: name => { result.picked = name; },
      onOpenList,
    }) as AnyElement;
    return { result, tree };
  };
  const inputOf = (tree: AnyElement) => {
    const input = elementsOf(tree).find(element => element.type === 'input');
    expect(input, 'combo input').toBeTruthy();
    return input!.props as {
      value: string; role?: string; 'aria-expanded'?: boolean; 'aria-controls'?: string; 'aria-activedescendant'?: string;
      onClick(event: { target: unknown }): void; onKeyDown(event: { key: string; preventDefault(): void }): void;
      onChange(event: { target: { value: string } }): void; onBlur(): void;
    };
  };
  const optionsOf = (tree: AnyElement) => elementsOf(tree).filter(element => element.props.role === 'option')
    .map(element => ({ element, props: element.props as { id: string; 'aria-selected'?: boolean; onClick(): void; onMouseDown(event: { preventDefault(): void }): void; className?: string } }));
  const notesOf = (tree: AnyElement) => elementsOf(tree).filter(element => element.props.className === 'combo-note')
    .map(element => renderToStaticMarkup(element as AnyElement));

  it('is a plain input without a list and a combobox with one', () => {
    const { tree } = comboOf({ entry: null });
    const input = inputOf(tree);
    expect(input.role).toBe(undefined);
    expect(input['aria-expanded']).toBe(undefined);
    expect(renderToStaticMarkup(tree)).toContain('value=""');
    const listed = inputOf(comboOf().tree);
    expect(listed.role).toBe('combobox');
    expect(listed['aria-expanded']).toBe(false);
    expect(listed['aria-controls']).toBe('obs-scene-choices');
  });

  it('opens on click, filtered by what is typed, and offers every savable name', () => {
    const { tree, result } = comboOf({ value: 'ca' });
    inputOf(tree).onClick({ target: null });
    expect(result.opened).toBe(true);
    expect(result.active).toBe(0);
    // Filtering is case-insensitive on the trimmed text.
    const open = comboOf({ value: 'ca', open: true });
    const names = optionsOf(open.tree).map(option => renderToStaticMarkup(option.element));
    expect(names).toHaveLength(2);
    expect(renderToStaticMarkup(open.tree)).not.toContain('Games');
    // Typing keeps the choices open and never closes them; picking does.
    const typing = comboOf({ open: true });
    inputOf(typing.tree).onChange({ target: { value: 'Cam' } });
    expect(typing.result.typed).toBe('Cam');
    expect(typing.result.opened).toBe(undefined);
    const pick = comboOf({ open: true, active: 1 });
    optionsOf(pick.tree)[1].props.onClick();
    expect(pick.result.picked).toBe('cam 2');
    expect(pick.result.opened).toBe(false);
    // The exact current value is marked selected, options keep the popup on mousedown.
    const current = comboOf({ value: 'Live', open: true });
    const selected = optionsOf(current.tree).find(option => option.props['aria-selected']);
    // The query "Live" leaves one match.
    expect(selected?.props.id).toBe('obs-scene-choice-0');
    selected!.props.onMouseDown({ preventDefault() {} });
  });

  it('moves with the arrow keys, picks with Enter and closes with Escape or blur', () => {
    const open = comboOf({ open: true, active: 0 });
    const input = inputOf(open.tree);
    input.onKeyDown({ key: 'ArrowDown', preventDefault() {} });
    expect(open.result.active).toBe(1);
    input.onKeyDown({ key: 'ArrowUp', preventDefault() {} });
    expect(open.result.active).toBe(0);
    // ArrowUp never leaves the first match.
    input.onKeyDown({ key: 'ArrowUp', preventDefault() {} });
    expect(open.result.active).toBe(0);
    // An out-of-range active option clamps to the last match, where ArrowDown stays.
    const atEnd = comboOf({ open: true, active: 99 });
    expect(renderToStaticMarkup(atEnd.tree)).toContain('aria-activedescendant="obs-scene-choice-5"');
    inputOf(atEnd.tree).onKeyDown({ key: 'ArrowDown', preventDefault() {} });
    expect(atEnd.result.active).toBe(5);
    const enter = comboOf({ open: true, active: 2 });
    inputOf(enter.tree).onKeyDown({ key: 'Enter', preventDefault() {} });
    expect(enter.result.picked).toBe('Games');
    expect(enter.result.opened).toBe(false);
    const closed = comboOf({ active: 2 });
    inputOf(closed.tree).onKeyDown({ key: 'Enter', preventDefault() {} });
    expect(closed.result.picked).toBe(undefined);
    for (const key of ['Escape', 'ArrowUp']) {
      const silent = comboOf({ active: 2 });
      inputOf(silent.tree).onKeyDown({ key, preventDefault() {} });
      expect(silent.result.opened, key).toBe(undefined);
    }
    const blur = comboOf({ open: true });
    inputOf(blur.tree).onBlur();
    expect(blur.result.opened).toBe(false);
    // ArrowDown opens a closed combobox.
    const opening = comboOf();
    inputOf(opening.tree).onKeyDown({ key: 'ArrowDown', preventDefault() {} });
    expect(opening.result.opened).toBe(true);
  });

  it('says what the list is doing and keeps long or unmatched names typing', () => {
    const loading = comboOf({ entry: { status: 'loading' }, open: true });
    expect(notesOf(loading.tree)).toHaveLength(1);
    expect(notesOf(loading.tree)[0]).toContain('Looking up OBS…');
    const failed = comboOf({ entry: { status: 'failed', error: 'OBS refused GetSourceFilterList (no such source)' }, open: true });
    expect(notesOf(failed.tree)[0]).toContain('OBS refused GetSourceFilterList (no such source)');
    const empty = comboOf({ value: 'zzz', open: true });
    expect(optionsOf(empty.tree)).toHaveLength(0);
    expect(notesOf(empty.tree)[0]).toContain('Nothing in the OBS list matches. The name you type is kept.');
    // Names a profile can never reference are not offered, but typing one is kept.
    const long: ObsNameList = { status: 'ready', names: ['x'.repeat(129), 'ok', 'y'.repeat(200)] };
    const filtered = comboOf({ entry: long, open: true });
    expect(optionsOf(filtered.tree).map(option => option.props.id)).toEqual(['obs-scene-choice-0']);
    inputOf(filtered.tree).onChange({ target: { value: 'x'.repeat(129) } });
    expect(filtered.result.typed).toBe('x'.repeat(129));
    // More matches than shown say how many; 50 stay offered.
    const many: ObsNameList = { status: 'ready', names: Array.from({ length: 55 }, (_, index) => `S${index}`) };
    const paged = comboOf({ entry: many, open: true });
    expect(optionsOf(paged.tree)).toHaveLength(50);
    expect(notesOf(paged.tree)[0]).toContain('5 more — keep typing to narrow the list.');
  });

  it('fetches per-name lists when its choices open', () => {
    let requested: string | null = null;
    const once = comboOf({}, () => { requested = 'once'; });
    inputOf(once.tree).onClick({ target: null });
    expect(requested).toBe('once');
    // Already open: no second fetch.
    const open = comboOf({ open: true }, () => { requested = 'twice'; });
    inputOf(open.tree).onClick({ target: null });
    expect(requested).toBe('once');
    // Without a list there is nothing to fetch.
    const plain = comboOf({ entry: null }, () => { requested = 'plain'; });
    inputOf(plain.tree).onClick({ target: null });
    expect(requested).toBe('once');
  });

  it('edits a conditional: the condition, a Then list that cannot be emptied and an optional Otherwise list', () => {
    const markup = render({ type: 'conditional', when: { output_volume_at_least: 40 }, then: [{ type: 'toggle_mute' }], else: [{ type: 'set_volume', percent: 20 }] });
    expect(markup).toContain('<label for="conditional-when">If</label>');
    expect(markup).toContain('<label class="spaced-label" for="conditional-volume">Volume (%)</label>');
    expect(markup).toContain('then-step-1-action');
    expect(markup).toContain('else-step-1-action');
    expect(markup).toContain('aria-label="Remove then step 1"');
    expect(markup).toMatch(/<button[^>]*disabled=""[^>]*aria-label="Remove then step 1"/);
    expect(markup).toContain('aria-label="Remove otherwise step 1"');
    expect(markup).not.toMatch(/<button[^>]*disabled=""[^>]*aria-label="Remove otherwise step 1"/);
    // An output condition and non-OBS steps need no OBS connection.
    expect(markup).not.toContain('OBS connection');
    expectAccessible(markup);
    const yesNo = render({ type: 'conditional', when: { obs_recording: false }, then: [{ type: 'obs_record', op: 'start' }] });
    expect(yesNo).toContain('for="conditional-value"');
    expect(hasOption(yesNo, 'false', 'False', true)).toBe(true);
    expect(yesNo).toContain('OBS');
    expect(yesNo).not.toContain('else-step-1-action');
    expectAccessible(yesNo);
    // Neither list offers a conditional or a multi-action as a step.
    expect(markup.match(/>If \/ else<\/span>/g)).toHaveLength(1);
  });

  it('edits several tests as a group: a row each, arrows and Remove for each, and how they combine', () => {
    const one = render({ type: 'conditional', when: { output_muted: true }, then: [{ type: 'toggle_mute' }] });
    expect(one).toContain('for="conditional-when">If</label>');
    expect(one).toContain('id="conditional-add"');
    expect(one).toContain('Add OR group');
    expect(one).not.toContain('conditional-mode');
    expect(one).not.toContain('Move this test');
    const two = render({ type: 'conditional', when: { any: [{ output_muted: true }, { obs_streaming: false }] }, then: [{ type: 'toggle_mute' }] });
    expect(two).toContain('for="conditional-mode">If</label>');
    expect(two).toContain('for="conditional-when-1">Test</label>');
    expect(two).toContain('for="conditional-when-2">Or</label>');
    expect(two).toContain('for="conditional-value-2"');
    expect(two.match(/aria-label="Remove this test"/g)).toHaveLength(2);
    expect(two.match(/aria-label="Move this test up"/g)).toHaveLength(2);
    expect(hasOption(two, 'any', 'any one of these is true (OR)', true)).toBe(true);
    expect(two).toContain('Add AND group');
    expect(two).toContain('OBS must be running');
    // Each test has a grip to drag it by; the group itself is the root, so it has none.
    expect(two.match(/aria-label="Drag this test to move it"/g)).toHaveLength(2);
    expect(two).not.toContain('Drag this group');
    expectAccessible(two);
    const and = render({ type: 'conditional', when: { all: [{ output_muted: true }, { output_volume_at_least: 20 }] }, then: [{ type: 'toggle_mute' }] });
    expect(and).toContain('for="conditional-when-2">And</label>');
    expect(and).toContain('for="conditional-volume-2"');
    expect(and).not.toContain('OBS must be running');
    expectAccessible(and);
    const timer = render({ type: 'conditional', when: { timer_running: false }, then: [{ type: 'toggle_mute' }] });
    expect(hasOption(timer, 'timer_running', 'A timer is running', true)).toBe(true);
    expect(timer).toContain('no timer is running');
    expect(timer).not.toContain('OBS must be running');
    const app = render({ type: 'conditional', when: { focused_app: 'com.apple.Safari' }, then: [{ type: 'toggle_mute' }] });
    expect(hasOption(app, 'focused_app', 'The front app is', true)).toBe(true);
    expect(app).toContain('id="conditional-app"');
    expect(app).toContain('value="com.apple.Safari"');
    expect(app).not.toContain('for="conditional-value"');
    expect(app).not.toContain('OBS must be running');
    expectAccessible(app);
    const eight = render({ type: 'conditional', when: { all: Array.from({ length: 8 }, () => ({ output_muted: true })) }, then: [{ type: 'toggle_mute' }] });
    expect(eight).toMatch(/<button[^>]*id="conditional-add"[^>]*disabled=""|<button[^>]*disabled=""[^>]*id="conditional-add"/);
  });

  it('draws groups inside groups, each with its own mode, grip and buttons', () => {
    const markup = render({ type: 'conditional', then: [{ type: 'toggle_mute' }],
      when: { all: [{ output_muted: true }, { any: [{ timer_running: true }, { output_volume_at_least: 10 }] }] } });
    expect(markup).toContain('for="conditional-mode">If</label>');
    expect(markup).toContain('for="conditional-mode-2">If</label>');
    expect(markup).toContain('for="conditional-when-2-1">Test</label>');
    expect(markup).toContain('for="conditional-volume-2-2"');
    expect(hasOption(markup, 'any', 'any one of these is true (OR)', true)).toBe(true);
    expect(markup).toContain('aria-label="Drag this group to move it"');
    expect(markup).toContain('aria-label="Move this group up"');
    expect(markup).toContain('aria-label="Remove this group"');
    expect(markup).toContain('the output is muted and (a timer is running or the output volume is at least 10%)');
    expect(markup).toContain('Add AND group');
    expectAccessible(markup);
    // At three levels a group takes no more groups, but tests still join it.
    const full = render({ type: 'conditional', then: [{ type: 'toggle_mute' }],
      when: { all: [{ output_muted: true }, { any: [{ timer_running: true }, { all: [{ output_muted: false }, { timer_running: false }] }] }] } });
    expectAccessible(full);
  });

  it('draws an if / else inside a list with its own tests and lists, ids led by the steps that reach it', () => {
    const markup = render({ type: 'conditional', when: { output_muted: true }, then: [{ type: 'toggle_mute' },
      { type: 'conditional', when: { timer_running: true }, then: [{ type: 'set_volume', percent: 10 }], else: [{ type: 'toggle_mute' }] }], else: [{ type: 'toggle_mute' }] });
    expect(markup).toContain('for="then-2-conditional-when">If</label>');
    expect(markup).toContain('id="then-2-then-step-1-action"');
    expect(markup).toContain('id="then-2-else-step-1-action"');
    expect(markup).toContain('id="then-2-then-add"');
    expect(markup).toContain('aria-label="Move then step 2 up"');
    expect(markup).toContain('aria-label="Drag this step to move it"');
    expect(markup).toContain('flow-nested');
    expectAccessible(markup);
  });

  it('names the declared variables in tests and in the variable actions, and says when none are declared', () => {
    const variables = [{ name: 'takes', value: 0 }, { name: 'live', value: false }, { name: 'scene', value: 'intro' }];
    const withVariables = (action: BindingAction) => renderToStaticMarkup(<VariablesContext.Provider value={variables}>
      <ActionFields action={action} fader={false} selectorKey="k" onChange={() => {}} /></VariablesContext.Provider>);
    const test = withVariables({ type: 'conditional', when: { variable_at_least: { name: 'takes', value: 3 } }, then: [{ type: 'toggle_variable', name: 'live' }] });
    expect(hasOption(test, 'variable_at_least', 'A number variable is at least', true)).toBe(true);
    expect(test).toContain('for="conditional-variable-name">Number variable</label>');
    expect(hasOption(test, 'takes', 'takes', true)).toBe(true);
    expect(test).not.toContain('>scene</option>');
    expect(test).toContain('for="conditional-variable-value">At least</label>');
    expect(test).toContain('for="then-step-1-variable-name">On / off variable</label>');
    expect(test).toContain('takes is at least 3');
    expectAccessible(test);
    const equal = withVariables({ type: 'conditional', when: { variable_is: { name: 'scene', value: 'intro' } }, then: [{ type: 'add_to_variable', name: 'takes', amount: -2 }] });
    expect(equal).toContain('for="conditional-variable-value">Is equal to</label>');
    expect(equal).toContain('value="intro"');
    expect(equal).toContain('for="then-step-1-variable-amount">Add (negative to subtract)</label>');
    expectAccessible(equal);
    const set = withVariables({ type: 'set_variable', name: 'live', value: true });
    expect(set).toContain('for="variable-name">Variable</label>');
    expect(hasOption(set, 'on', 'On', true)).toBe(true);
    // An undeclared name is kept and marked, never swapped silently.
    const missing = withVariables({ type: 'toggle_variable', name: 'gone' });
    expect(missing).toContain('gone (not declared)');
    // Nothing declared: the choices say where to add one.
    const none = render({ type: 'toggle_variable', name: '' });
    expect(none).toContain('<button type="button" class="link-button">Add one under Variables</button>');
    expectAccessible(none);
    // With nothing to compare against yet, no value field appears (and no bool default is implied).
    const noneTest = render({ type: 'conditional', when: { variable_is: { name: '', value: false } }, then: [{ type: 'toggle_mute' }] });
    expect(noneTest).toContain('Choose a variable');
    expect(noneTest).not.toContain('Is equal to');
    expect(noneTest).not.toContain('is compared with');
    const noneSet = render({ type: 'set_variable', name: '', value: false });
    expect(noneSet).not.toContain('Set it to');
  });
});

describe('app picker', () => {
  const invoke: Invoke = <T,>() => Promise.resolve(null as T);
  const withDesktop = (action: BindingAction) => renderToStaticMarkup(<ActionFields action={action} fader={false} selectorKey="k" onChange={() => {}} invoke={invoke} />);
  const finder = { bundle_id: 'com.apple.finder', name: 'Finder' };
  const music = { bundle_id: 'com.apple.Music', name: 'Music' };
  const state = (over: Partial<AppPickerState> = {}): AppPickerState => ({ apps: [music, finder], installedName: undefined, typing: false, choosing: false, error: null, ...over });
  const picker = (bundleId: string, over: Partial<AppPickerState> | null = {}, inline = false) => renderToStaticMarkup(<AppPicker inputId="conditional-app" bundleId={bundleId} label="Front app" inline={inline}
    hint="Hint." state={over === null ? null : state(over)} onChange={() => {}} />);

  it('reaches the front-app test of an if / else, at the top level, in a multi-action and in a nested block', () => {
    const top = withDesktop({ type: 'conditional', when: { focused_app: 'com.apple.finder' }, then: [{ type: 'toggle_mute' }] });
    expect(top).toMatch(/<button type="button" id="conditional-app" class="action-picker-trigger app-picker-trigger" aria-haspopup="listbox" aria-expanded="false"/);
    expect(top).toContain('aria-labelledby="conditional-app-label conditional-app"');
    expect(top).toContain('Enter a bundle ID instead');
    expect(top).toContain('<label id="conditional-app-label" class="sr-only" for="conditional-app">Front app</label>');
    expect(top).toContain('flow-test-line');
    expect(top).toContain('&quot;Otherwise do&quot; runs in every other app.');
    expect(top).not.toContain('swap the two lists');
    // Closed, the list and its rows are not rendered.
    expect(top).not.toContain('class="app-picker-list"');
    expectAccessible(top);
    const nested = withDesktop({ type: 'conditional', when: { output_muted: true }, then: [{ type: 'conditional', when: { focused_app: 'com.apple.Music' }, then: [{ type: 'toggle_mute' }] }] });
    expect(nested).toMatch(/<button type="button" id="then-1-conditional-app"[^>]*aria-haspopup="listbox"/);
    const steps = withDesktop({ type: 'multi_action', actions: [{ type: 'launch_app', bundle_id: 'com.apple.finder' }, { type: 'toggle_mute' }] });
    expect(steps).toMatch(/<button type="button" id="step-1-app-bundle-id"[^>]*aria-haspopup="listbox"/);
    expect(steps).toContain('Other app… for any other installed app');
    const open = withDesktop({ type: 'launch_app', bundle_id: 'com.apple.finder' });
    expect(open).toContain('<label id="app-bundle-id-label" for="app-bundle-id">App</label>');
    expectAccessible(open);
  });

  it('stays the plain bundle ID field without a desktop backend', () => {
    const plain = picker('com.apple.Safari', null);
    expect(plain).toContain('<label for="conditional-app">Application bundle ID</label>');
    expect(plain).toContain('value="com.apple.Safari"');
    expect(plain).not.toContain('Choose app…');
    expect(plain).not.toContain('aria-haspopup');
  });

  it('shows the stored running app by name with its icon, matched case-insensitively', () => {
    const markup = picker('COM.APPLE.FINDER', { icons: new Map([['com.apple.finder', 'iVBORw0K']]) });
    expect(markup).toContain('<img class="app-icon" src="data:image/png;base64,iVBORw0K" alt="" width="20" height="20"/><span class="action-picker-trigger-label">Finder</span>');
    expect(markup).not.toContain('Bundle ID:');
    expect(markup).not.toContain('role="status"');
    // Until its icon arrives the trigger shows the neutral placeholder.
    expect(picker('com.apple.finder')).toMatch(/<span class="app-icon app-icon-placeholder" aria-hidden="true"><svg[^>]*lucide-app-window/);
    expect(picker('')).toContain('<span class="action-picker-trigger-label">Choose an app…</span>');
  });

  it('names a stored app that is not running, or says when none is installed', () => {
    const installed = picker('com.apple.Safari', { installedName: 'Safari', icons: new Map([['com.apple.Safari', 'U2FmYXJp']]) });
    expect(installed).toContain('src="data:image/png;base64,U2FmYXJp" alt="" width="20" height="20"/><span class="action-picker-trigger-label">Safari</span>');
    expect(installed).toContain('Bundle ID: com.apple.Safari');
    expect(installed).toContain('aria-describedby="conditional-app-note"');
    const pending = picker('com.apple.Safari');
    expect(pending).toContain('<span class="action-picker-trigger-label">com.apple.Safari</span>');
    expect(pending).not.toContain('role="status"');
    const missing = picker('com.example.gone', { installedName: null });
    expect(missing).toContain('<span class="action-picker-trigger-label">com.example.gone</span>');
    expect(missing).toMatch(/<p id="conditional-app-note" class="fine-print" role="status">No installed app has the bundle ID com.example.gone.<\/p>/);
  });

  it('opens a searchable list of apps with icons, the stored one checked, then Other app…', () => {
    const icons = new Map<string, string | null>([['com.apple.Music', 'TXVzaWM='], ['com.apple.finder', null]]);
    const recent = [{ bundle_id: 'com.apple.Safari', name: 'Safari' }, finder];
    const markup = picker('com.apple.finder', { icons, recent, list: { open: true, query: '', active: 0 } });
    expect(markup).toContain('aria-expanded="true" aria-controls="conditional-app-list"');
    expect(markup).toMatch(/<input id="conditional-app-search" type="search" role="combobox" aria-expanded="true" aria-controls="conditional-app-list" aria-autocomplete="list" aria-activedescendant="conditional-app-option-0"/);
    expect(markup).toContain('<label class="sr-only" for="conditional-app-search">Search apps</label>');
    expect(markup).toContain('<div id="conditional-app-list" role="listbox" aria-label="Apps" class="app-picker-list">');
    // Running now by name, Finder first and checked; its icon failed, so it keeps the placeholder.
    expect(markup).toMatch(/<div role="group" aria-labelledby="conditional-app-group-running"><div id="conditional-app-group-running" role="presentation" class="picker-group-label">Running now<\/div><div id="conditional-app-option-0" role="option" aria-selected="true" title="com.apple.finder" class="app-option active"><span class="app-icon app-icon-placeholder"[^]*?Finder<\/span><svg[^>]*lucide-check/);
    expect(markup).toContain('<div id="conditional-app-option-1" role="option" aria-selected="false" title="com.apple.Music" class="app-option"><img class="app-icon" src="data:image/png;base64,TXVzaWM=" alt="" width="20" height="20"/><span class="app-option-name">Music</span></div>');
    // Recent keeps only the apps not running now.
    expect(markup).toContain('<div id="conditional-app-option-2" role="option" aria-selected="false" title="com.apple.Safari" class="app-option">');
    expect(markup.match(/title="com.apple.finder"/g)).toHaveLength(2);
    expect(markup).toMatch(/<div id="conditional-app-other" role="option" aria-selected="false" class="app-option app-option-other">[^]*Other app…<\/span><\/div><\/div><\/div><\/div>/);
    expectAccessible(markup);
  });

  it('filters the list by the search text and says when nothing matches', () => {
    const music = picker('', { list: { open: true, query: 'mus', active: 0 } });
    expect(music).toContain('Music</span>');
    expect(music).not.toContain('Finder</span>');
    const none = picker('', { list: { open: true, query: 'zzz', active: 0 } });
    expect(none).toContain('<p class="picker-empty" role="status">No app matches “zzz”.</p>');
    // With no app rows, the first option is Other app….
    expect(none).toContain('aria-activedescendant="conditional-app-other"');
    expect(none).not.toContain('role="group"');
    expect(picker('', { apps: [], list: { open: true, query: '', active: 0 } })).toContain('No running apps found.');
  });

  it('offers typing the bundle ID with a visible label and the found name, and shows picker errors', () => {
    const typing = picker('com.apple.finder', { typing: true, installedName: 'Finder' }, true);
    expect(typing).toContain('<label id="conditional-app-label" for="conditional-app">App bundle ID</label>');
    expect(typing).toMatch(/<input id="conditional-app"[^>]*value="com.apple.finder"/);
    expect(typing).toContain('App: <strong>Finder</strong>');
    expect(typing).toContain('Pick the app by name instead');
    expect(typing).toContain('Choose app…</button>');
    const failed = picker('com.apple.finder', { error: 'No picker.', choosing: true });
    expect(failed).toContain('<p class="field-error" role="alert">No picker.</p>');
    expect(failed).toMatch(/<button type="button" id="conditional-app"[^>]*aria-busy="true"[^>]*>.*Choosing…<\/span>/);
  });

  it('says what happens when the Otherwise list is empty', () => {
    const markup = withDesktop({ type: 'conditional', when: { output_muted: true }, then: [{ type: 'toggle_mute' }] });
    expect(markup).toContain('<h4 class="spaced-label">Then do</h4>');
    expect(markup).toContain('<h4 class="spaced-label">Otherwise do (optional)</h4>');
    expect(markup.match(/Nothing happens\./g)).toHaveLength(1);
    const both = withDesktop({ type: 'conditional', when: { output_muted: true }, then: [{ type: 'toggle_mute' }], else: [{ type: 'toggle_mute' }] });
    expect(both).not.toContain('Nothing happens.');
  });
});

const twitchView = (overrides: Partial<TwitchCatalogView> = {}): TwitchCatalogView => ({
  desktop: true, status: 'ready', error: null, connection: { state: 'connected', message: 'Signed in to Twitch.' },
  names: ['Just Chatting', 'Minecraft'], categories: { status: 'ready', names: ['Just Chatting', 'Minecraft'] },
  refresh: () => {}, search: () => {}, ...overrides,
});

describe('twitch fields', () => {
  const renderTwitch = (action: BindingAction, twitch?: TwitchCatalogView) =>
    renderToStaticMarkup(ActionFields({ action, fader: false, selectorKey: 'k', onChange: () => {}, onSetUpObs: () => {}, twitch }));

  it('edits every operation from one editor with an Operation select and one status', () => {
    const markup = renderTwitch({ type: 'twitch_clear_chat' }, twitchView());
    expect(markup).toContain('<label for="twitch-operation">Operation</label>');
    for (const [type, label] of Object.entries(twitchOperationLabels)) expect(hasOption(markup, type, label)).toBe(true);
    expect(hasOption(markup, 'twitch_clear_chat', twitchOperationLabels.twitch_clear_chat, true)).toBe(true);
    expect(markup).toContain('Deletes every chat message on your own channel.');
    expect(markup).toContain('>Connected</span>');
    expect(markup.match(/Connects to Twitch over the internet/g)).toHaveLength(1);
    expectAccessible(markup);
  });

  it('edits the chat message, the mode ops with their durations, the ad length and the stream info', () => {
    const message = renderTwitch({ type: 'twitch_chat_message', message: 'hello chat' });
    expect(message).toContain('<label for="twitch-message">Chat message</label>');
    expect(message).toContain('>hello chat</textarea>');
    expect(message).not.toContain('role="alert"');
    expect(message).toContain('up to 500 characters');
    expectAccessible(message);
    const blank = renderTwitch({ type: 'twitch_chat_message', message: '' });
    expect(blank).toContain('role="alert"');
    const emote = renderTwitch({ type: 'twitch_emote_mode', op: 'on' });
    expect(hasOption(emote, 'on', 'Turn on', true)).toBe(true);
    expect(emote).toContain('Toggle reads the current state from Twitch first');
    const followers = renderTwitch({ type: 'twitch_followers_mode', op: 'toggle', duration_minutes: 60 });
    expect(followers).toMatch(/id="twitch-followers-minutes"[^>]*min="0"[^>]*max="129600"/);
    const slow = renderTwitch({ type: 'twitch_slow_mode', op: 'off', duration_seconds: 30 });
    expect(slow).toMatch(/id="twitch-slow-seconds"[^>]*min="3"[^>]*max="120"/);
    const ad = renderTwitch({ type: 'twitch_play_ad', length_seconds: 60 });
    expect(hasOption(ad, '60', '60 s', true)).toBe(true);
    expect(hasOption(ad, '45', '45 s', false)).toBe(false);
    const info = renderTwitch({ type: 'twitch_set_stream_info', title: 'Late', category: 'Just Chatting' }, twitchView());
    expect(info).toContain('<label for="twitch-title">Stream title</label>');
    expect(info).toContain('value="Late"');
    expect(info).toMatch(/id="twitch-category"[^>]*role="combobox"/);
    expect(info).toContain('value="Just Chatting"');
    expect(info).not.toContain('field-warning');
    expectAccessible(info);
    const unknown = renderTwitch({ type: 'twitch_set_stream_info', title: 'Late', category: 'Chess' }, twitchView());
    expect(unknown).toContain('Twitch does not list this category right now.');
    const marker = renderTwitch({ type: 'twitch_create_stream_marker', description: 'boss' });
    expect(marker).toContain('<label for="twitch-marker-description">Marker description (optional)</label>');
    expect(marker).toContain('value="boss"');
    const clip = renderTwitch({ type: 'twitch_create_clip' });
    expect(clip).toContain('Creates a clip of your own channel');
    expect(renderTwitch({ type: 'twitch_open_last_clip' })).toContain('default browser');
  });

  it('shows the status once per editor, not per step, and the category field is a plain input without a list', () => {
    const inStep = renderTwitch({ type: 'multi_action', actions: [
      { type: 'twitch_clear_chat' }, { type: 'twitch_emote_mode', op: 'toggle' }, { type: 'streamlabs_transition' },
    ] });
    expect(ids(inStep)).toEqual(expect.arrayContaining(['step-1-twitch-operation', 'step-2-twitch-mode-op']));
    expect(inStep.match(/Connects to Twitch over the internet/g)).toHaveLength(1);
    expect(inStep.match(/Remote Control on/g)).toHaveLength(1);
    const plain = renderTwitch({ type: 'twitch_set_stream_info', title: 'Late', category: 'Chess' }, twitchView({ status: 'failed', names: null, categories: null }));
    expect(plain).not.toMatch(/id="twitch-category"[^>]*role="combobox"/);
    expect(plain).toContain('Could not reach Twitch; typed names still work.');
    expect(renderTwitch({ type: 'twitch_set_stream_info', title: 'Late' })).not.toMatch(/id="twitch-category"[^>]*role="combobox"/);
  });

  it('wires the Refresh press and the Set up button of the connection note', () => {
    let refreshed = false;
    let setUp = false;
    const tree = TwitchConnection({ onSetUp: () => { setUp = true; }, twitch: twitchView({ refresh: () => { refreshed = true; } }) }) as unknown as ReactElement;
    const buttons = (function collect(node: ReactNode): ReactElement[] {
      if (!isValidElement(node)) return [];
      const children = (node.props as { children?: ReactNode }).children;
      return [node, ...[children].flat().flatMap(collect)];
    })(tree).filter(element => element.type === 'button');
    const refresh = buttons.find(element => String((element.props as { className?: string }).className).includes('button compact'))!;
    (refresh.props as { onClick(): void }).onClick();
    expect(refreshed).toBe(true);
    const setup = buttons.find(element => (element.props as { className?: string }).className === 'obs-setup')!;
    (setup.props as { onClick(): void }).onClick();
    expect(setUp).toBe(true);
    const bare = renderToStaticMarkup(TwitchConnection({ twitch: twitchView() }));
    expect(bare).not.toContain('obs-setup');
    // The step-level editor (prefix set) renders no connection note.
    const stepped = renderToStaticMarkup(TwitchFields({ action: { type: 'twitch_clear_chat' }, prefix: 'step-1-', onChange: () => {}, twitch: twitchView() }));
    expect(stepped).not.toContain('obs-connection');
    expect(stepped).toContain('id="step-1-twitch-operation"');
  });
});
