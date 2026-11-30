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
