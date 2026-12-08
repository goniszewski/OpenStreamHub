// @vitest-environment jsdom
import { act, useState } from 'react';
import { afterEach, describe, expect, it } from 'vitest';
import type { Invoke } from './profile-session';
import { ActionFields } from './ActionFields';
import { PluginKeyNote } from './PluginFields';
import { render } from './dom-test';
import type { Rendered } from './dom-test';
import type { BindingAction } from './contracts';
import { PluginsContext } from './plugins-context';
import type { PluginListing } from './plugins-model';
import { VariablesContext } from './variables-context';
import { lights, listing } from './plugins-test-data';

let view: Rendered | null = null;
afterEach(() => { view?.unmount(); view = null; });

function Harness({ initial, seen, plugins = listing, invoke, fader = false }: { initial: BindingAction; seen: BindingAction[]; plugins?: PluginListing | null; invoke?: Invoke; fader?: boolean }) {
  const [action, setAction] = useState<BindingAction | null>(initial);
  return <VariablesContext.Provider value={[{ name: 'room', value: 'desk' }]}>
    <PluginsContext.Provider value={{ listing: plugins, error: null, refresh: () => {} }}>
      <ActionFields action={action} fader={fader} selectorKey={fader ? 'm005s:0:position_changed:' : 'm4315:root:0:pressed:'} invoke={invoke} onChange={next => { if (next) seen.push(next); setAction(next); }} />
    </PluginsContext.Provider>
  </VariablesContext.Provider>;
}

function type(input: HTMLInputElement, value: string) {
  act(() => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!.call(input, value);
    input.dispatchEvent(new Event('input', { bubbles: true }));
  });
}

const choose = (view: Rendered, select: string, value: string) => {
  view.click(view.$(`#${select}`));
  view.click(view.$(`#${select}-list [data-value="${value}"]`));
};

describe('plugin action fields in the DOM', () => {
  it('offers a fader only the plugins and actions that follow one, and says so of one that does not', () => {
    const dimmer = { ...lights, id: 'com.example.dimmer', name: 'Dimmer', actions: [{ id: 'toggle', label: 'Toggle' }, { id: 'level', label: 'Level', fader: true }] };
    const plugins: PluginListing = { ...listing, plugins: [...listing.plugins, { folder: 'com.example.dimmer', manifest: dimmer, fingerprint: 'f2', approval: 'enabled', secrets: [] }] };
    const seen: BindingAction[] = [];
    view = render(<Harness fader plugins={plugins} initial={{ type: 'plugin', plugin: '', min_version: '1.0.0', action: '' }} seen={seen} />);
    // Lights has no fader action, so the fresh pick is Dimmer's fader action.
    expect(seen.at(-1)).toEqual({ type: 'plugin', plugin: 'com.example.dimmer', min_version: '1.2.0', action: 'level' });
    expect(view.container.textContent).toContain('Each move of the fader runs this action');
    view.unmount();
    view = render(<Harness fader plugins={plugins} initial={{ type: 'plugin', plugin: 'com.example.dimmer', min_version: '1.0.0', action: 'toggle' }} seen={[]} />);
    expect(view.container.textContent).toContain('Dimmer: Toggle does not follow a fader');
  });

  it('suggests the values a plugin offers for a lookup field, asked once on focus and again when the other fields change', async () => {
    const looking: PluginListing = { ...listing, plugins: listing.plugins.map(plugin => plugin.manifest ? {
      ...plugin, manifest: { ...lights, actions: lights.actions.map(action => ({ ...action, params: action.params?.map(param => param.id === 'entity' ? { ...param, lookup: true } : param) })) },
    } : plugin) };
    const calls: [string, unknown][] = [];
    let answer: (values: unknown) => void = () => {};
    let refuse: (error: string) => void = () => {};
    const invoke = ((command: string, args?: unknown) => {
      calls.push([command, args]);
      return new Promise<unknown>((resolve, reject) => { answer = resolve; refuse = reject; });
    }) as Invoke;
    view = render(<Harness initial={{ type: 'plugin', plugin: 'com.example.lights', min_version: '1.2.0', action: 'set', params: { entity: 'light.d', mode: 'warm' } }}
      seen={[]} plugins={looking} invoke={invoke} />);
    const entity = view.$<HTMLInputElement>('#plugin-param-entity');
    expect(entity.getAttribute('list')).toBe('plugin-param-entity-values');
    expect(calls).toEqual([]);
    act(() => { entity.focus(); });
    act(() => { entity.blur(); entity.focus(); });
    // Asked once, with the other fields but not the one being filled in.
    expect(calls).toEqual([['plugin_lookup', { plugin: 'com.example.lights', kind: 'action', target: 'set', param: 'entity', params: { mode: 'warm' } }]]);
    expect(view.container.textContent).toContain('Asking Lights for suggestions');
    await act(async () => { answer([{ value: 'light.desk', label: 'Desk lamp' }, { value: 'light.hall', label: 'light.hall' }]); await Promise.resolve(); });
    const options = view.$$<HTMLOptionElement>('#plugin-param-entity-values option');
    expect(options.map(option => [option.value, option.textContent])).toEqual([['light.desk', 'Desk lamp'], ['light.hall', '']]);
    expect(view.container.textContent).toContain('2 suggestions from Lights');

    // Another field changes what the plugin may offer: the next focus asks again.
    choose(view, 'plugin-param-mode', 'cold');
    expect(view.$$('#plugin-param-entity-values option')).toHaveLength(0);
    act(() => { entity.blur(); entity.focus(); });
    expect(calls.at(-1)).toEqual(['plugin_lookup', { plugin: 'com.example.lights', kind: 'action', target: 'set', param: 'entity', params: { mode: 'cold' } }]);
    await act(async () => { refuse('Home is offline'); await Promise.resolve(); await Promise.resolve(); });
    expect(view.container.textContent).toContain('No suggestions from Lights: Home is offline');
    const again = view.$$<HTMLButtonElement>('button').find(button => button.textContent === 'Refresh suggestions')!;
    view.click(again);
    expect(calls).toHaveLength(3);
    // Typing is never held up: the field stays a plain text field.
    type(entity, 'light.kitchen');
    expect(entity.value).toBe('light.kitchen');
  });

  it('gives a text field without lookup no suggestions', () => {
    view = render(<Harness initial={{ type: 'plugin', plugin: 'com.example.lights', min_version: '1.2.0', action: 'set', params: { entity: 'a' } }}
      seen={[]} invoke={(async () => []) as Invoke} />);
    expect(view.$('#plugin-param-entity').getAttribute('list')).toBeNull();
    expect(view.container.textContent).not.toContain('suggestions');
  });

  it('takes the first installed plugin for a fresh pick and generates the form from its manifest', () => {
    const seen: BindingAction[] = [];
    view = render(<Harness initial={{ type: 'plugin', plugin: '', min_version: '1.0.0', action: '' }} seen={seen} />);
    expect(seen.at(-1)).toEqual({ type: 'plugin', plugin: 'com.example.lights', min_version: '1.2.0', action: 'toggle' });
    expect(view.container.querySelector('#plugin-param-entity')).toBeNull();

    choose(view, 'plugin-action', 'set');
    expect(seen.at(-1)).toEqual({ type: 'plugin', plugin: 'com.example.lights', min_version: '1.2.0', action: 'set', params: { level: 50, mode: 'warm' } });
    // The required light is missing until typed.
    expect(view.$('#plugin-param-entity-error').textContent).toBe('Light is required.');
    type(view.$<HTMLInputElement>('#plugin-param-entity'), 'light.{{room}}');
    expect(view.container.querySelector('#plugin-param-entity-error')).toBeNull();
    expect(seen.at(-1)).toMatchObject({ params: { entity: 'light.{{room}}' }, variables: ['entity'] });
    type(view.$<HTMLInputElement>('#plugin-param-level'), '140');
    expect(view.$('#plugin-param-level-error').textContent).toContain('between 0 and 100');
    view.click(view.$('#plugin-param-fade'));
    expect(seen.at(-1)).toMatchObject({ params: { fade: true } });
    // A secret has no input: it is in the Keychain.
    expect(view.$('#plugin-param-token').tagName).toBe('P');
    expect(view.$('#plugin-param-token').textContent).toContain('kept in the Keychain, never in the profile');
    expect(view.$('#plugin-param-token').textContent).toContain('It is set.');
    expect(view.container.querySelector('input[type="password"]')).toBeNull();
  });

  it('does not call a required secret missing, and moves a secret the profile still holds to the Keychain', async () => {
    const required: PluginListing = { ...listing, plugins: listing.plugins.map(plugin => plugin.manifest ? {
      ...plugin, secrets: [{ id: 'token', label: 'Token', set: false }],
      manifest: { ...lights, actions: lights.actions.map(action => ({ ...action, params: action.params?.map(param => param.id === 'token' ? { ...param, required: true } : param) })) },
    } : plugin) };
    const calls: [string, unknown][] = [];
    const invoke = (async (command: string, args?: unknown) => { calls.push([command, args]); }) as Invoke;
    const seen: BindingAction[] = [];
    view = render(<Harness initial={{ type: 'plugin', plugin: 'com.example.lights', min_version: '1.2.0', action: 'set', params: { entity: 'a', mode: 'warm', token: 'old-secret' } }}
      seen={seen} plugins={required} invoke={invoke} />);
    expect(view.$('#plugin-param-token').textContent).toContain('It is not set yet.');
    expect(view.container.textContent).not.toContain('Token is required');
    expect(view.container.textContent).toContain('This profile still holds a value for Token');
    const move = view.$$<HTMLButtonElement>('button').find(button => button.textContent === 'Move to the Keychain')!;
    view.click(move);
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    expect(calls).toEqual([['set_plugin_secret', { plugin: 'com.example.lights', param: 'token', value: 'old-secret' }]]);
    expect(seen.at(-1)).toEqual({ type: 'plugin', plugin: 'com.example.lights', min_version: '1.2.0', action: 'set', params: { entity: 'a', mode: 'warm' } });
    expect(view.container.textContent).toContain('Moved to the Keychain. Save the profile');
    expect(view.container.textContent).not.toContain('This profile still holds');
  });

  it('takes a moved secret out of the draft at the click, so edits made while the Keychain answers are kept', async () => {
    const calls: [string, unknown][] = [];
    let store: { resolve(): void; reject(reason: unknown): void } | null = null;
    const invoke = ((command: string, args?: unknown) => {
      calls.push([command, args]);
      return new Promise<void>((resolve, reject) => { store = { resolve, reject }; });
    }) as Invoke;
    const seen: BindingAction[] = [];
    const required: PluginListing = { ...listing, plugins: listing.plugins.map(plugin => plugin.manifest ? { ...plugin, secrets: [{ id: 'token', label: 'Token', set: false }] } : plugin) };
    view = render(<Harness initial={{ type: 'plugin', plugin: 'com.example.lights', min_version: '1.2.0', action: 'set', params: { entity: 'a', token: 'old' } }}
      seen={seen} plugins={required} invoke={invoke} />);
    view.click(view.$$<HTMLButtonElement>('button').find(button => button.textContent === 'Move to the Keychain')!);
    expect(seen.at(-1)).toEqual({ type: 'plugin', plugin: 'com.example.lights', min_version: '1.2.0', action: 'set', params: { entity: 'a' } });
    expect(view.container.textContent).toContain('storing it in the Keychain');
    // Edited while the Keychain has not answered yet (a prompt is open).
    type(view.$<HTMLInputElement>('#plugin-param-entity'), 'light.hall');
    const edited = seen.length;
    await act(async () => { store!.resolve(); await Promise.resolve(); await Promise.resolve(); });
    expect(seen.length).toBe(edited);
    expect(seen.at(-1)).toMatchObject({ params: { entity: 'light.hall' } });
    expect(view.container.textContent).toContain('Moved to the Keychain');
    expect(calls).toEqual([['set_plugin_secret', { plugin: 'com.example.lights', param: 'token', value: 'old' }]]);
  });

  it('says Undo brings a secret back when the Keychain refuses it', async () => {
    const invoke = (async () => { throw 'the Keychain is locked'; }) as Invoke;
    const seen: BindingAction[] = [];
    const required: PluginListing = { ...listing, plugins: listing.plugins.map(plugin => plugin.manifest ? { ...plugin, secrets: [{ id: 'token', label: 'Token', set: false }] } : plugin) };
    view = render(<Harness initial={{ type: 'plugin', plugin: 'com.example.lights', min_version: '1.2.0', action: 'set', params: { entity: 'a', token: 'old' } }}
      seen={seen} plugins={required} invoke={invoke} />);
    view.click(view.$$<HTMLButtonElement>('button').find(button => button.textContent === 'Move to the Keychain')!);
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    expect(view.container.textContent).toContain('Could not store it in the Keychain: the Keychain is locked. It is no longer in this draft; Undo puts it back.');
    expect(view.container.textContent).not.toContain('Moved to the Keychain');
  });

  it('asks before replacing a value the Keychain already holds', async () => {
    const calls: [string, unknown][] = [];
    const invoke = (async (command: string, args?: unknown) => { calls.push([command, args]); }) as Invoke;
    const seen: BindingAction[] = [];
    view = render(<Harness initial={{ type: 'plugin', plugin: 'com.example.lights', min_version: '1.2.0', action: 'set', params: { entity: 'a', token: 'old' } }}
      seen={seen} invoke={invoke} />);
    const named = (text: string) => view!.$$<HTMLButtonElement>('button').find(button => button.textContent === text);
    // The listing says Token is set: removing is the primary action and nothing offers a plain move.
    expect(named('Remove from the profile')!.className).toContain('primary');
    expect(named('Move to the Keychain')).toBeUndefined();
    view.click(named('Replace the stored value…')!);
    expect(view.container.textContent).toContain('The Keychain already holds a value for Token. Replace it');
    expect(calls).toEqual([]);
    view.click(named('Keep the stored value')!);
    expect(named('Replace')).toBeUndefined();
    view.click(named('Replace the stored value…')!);
    view.click(named('Replace')!);
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    expect(calls).toEqual([['set_plugin_secret', { plugin: 'com.example.lights', param: 'token', value: 'old' }]]);
    expect(seen.at(-1)).toMatchObject({ params: { entity: 'a' } });
  });

  it('can drop a secret from the profile without moving it', () => {
    const seen: BindingAction[] = [];
    view = render(<Harness initial={{ type: 'plugin', plugin: 'com.example.lights', min_version: '1.2.0', action: 'set', params: { entity: 'a', token: 'old' } }} seen={seen} />);
    expect(view.$$<HTMLButtonElement>('button').some(button => button.textContent === 'Move to the Keychain')).toBe(false);
    view.click(view.$$<HTMLButtonElement>('button').find(button => button.textContent === 'Remove from the profile')!);
    expect(seen.at(-1)).toEqual({ type: 'plugin', plugin: 'com.example.lights', min_version: '1.2.0', action: 'set', params: { entity: 'a' } });
    expect(view.container.textContent).toContain('Removed. Save the profile');
  });

  it('keeps a key whose plugin is missing and says why it will not run', () => {
    const seen: BindingAction[] = [];
    view = render(<Harness initial={{ type: 'plugin', plugin: 'com.example.gone', min_version: '1.0.0', action: 'x' }} seen={seen} />);
    expect(view.$('#plugin-problem').textContent).toContain('com.example.gone is not installed');
    expect(view.$('#plugin-id').textContent).toContain('com.example.gone (not installed)');
    expect(seen).toEqual([]);
  });

  it('says so when no plugin is installed', () => {
    view = render(<Harness initial={{ type: 'plugin', plugin: '', min_version: '1.0.0', action: '' }} seen={[]}
      plugins={{ folder: '/p', plugins: [] }} />);
    expect(view.container.textContent).toContain('No plugins are installed.');
    expect(view.container.textContent).toContain('Plugins folder: /p');
    expect(lights.actions.length).toBe(2);
  });
});

describe('the inspector line on a key a plugin draws', () => {
  const drawing: PluginListing = { ...listing, plugins: listing.plugins.map(plugin => plugin.manifest
    ? { ...plugin, manifest: { ...plugin.manifest, actions: [{ ...lights.actions[0], image: true }, lights.actions[1]] } } : plugin) };
  const noteFor = (bindings: { serial_number?: string; action: BindingAction }[], plugins: PluginListing | null = drawing) => {
    view?.unmount();
    view = render(<PluginsContext.Provider value={{ listing: plugins, error: null, refresh: () => {} }}><PluginKeyNote bindings={bindings} /></PluginsContext.Provider>);
    return view.container.querySelector('.plugin-draws-key')?.textContent ?? null;
  };
  const note = (action: BindingAction | undefined, plugins: PluginListing | null = drawing) =>
    noteFor(action ? [{ action }] : [], plugins);
  const toggle: BindingAction = { type: 'plugin', plugin: 'com.example.lights', min_version: '1.0.0', action: 'toggle' };

  it('says the plugin draws the key while a Live run uses it, only for an action that draws its keys', () => {
    expect(note(toggle)).toBe('The plugin draws this key while a Live run uses it. Here, in Test, and until its first picture, the key shows its own face.');
    expect(note({ ...toggle, action: 'set' })).toBeNull();
    expect(note(toggle, listing)).toBeNull();
    expect(note({ type: 'multi_action', actions: [toggle as Extract<BindingAction, { type: 'plugin' }>] })).toBeNull();
    expect(note(undefined)).toBeNull();
  });

  it('says the plugin may draw the key when a binding for one serial decides which runs', () => {
    const notify: BindingAction = { type: 'toggle_mute' };
    expect(noteFor([{ action: notify }, { serial_number: 'ABC', action: toggle }])).toContain('The plugin may draw this key');
    expect(noteFor([{ serial_number: 'ABC', action: toggle }, { action: notify }])).toContain('may draw');
    expect(noteFor([{ serial_number: 'ABC', action: notify }, { action: notify }])).toBeNull();
    // Without serials, only the first binding counts.
    expect(noteFor([{ action: notify }, { action: toggle }])).toBeNull();
  });

  it('says the plugin draws the dial screen while a dial function whose first binding runs its action is current', () => {
    view?.unmount();
    view = render(<PluginsContext.Provider value={{ listing: drawing, error: null, refresh: () => {} }}><PluginKeyNote bindings={[{ action: toggle }]} dial /></PluginsContext.Provider>);
    expect(view.container.querySelector('.plugin-draws-key')?.textContent).toBe('The plugin draws the dial screen while this function is current in a Live run, unless the dial screen is set to Off. Here, in Test, and until its first picture, the dial shows its own face.');
    view.unmount();
    view = render(<PluginsContext.Provider value={{ listing: drawing, error: null, refresh: () => {} }}><PluginKeyNote bindings={[{ serial_number: 'ABC', action: toggle }]} dial /></PluginsContext.Provider>);
    expect(view.container.querySelector('.plugin-draws-key')?.textContent).toContain('may draw the dial screen');
  });
});
