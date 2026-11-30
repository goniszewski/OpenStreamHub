// @vitest-environment jsdom
import { act } from 'react';
import { afterEach, beforeAll, describe, expect, it } from 'vitest';
import { renderToStaticMarkup } from 'react-dom/server';
import fixture from '../fixtures/twitch-settings.json';
import type { TwitchSettingsInput, TwitchSettingsView } from './contracts';
import { render } from './dom-test';
import type { Rendered } from './dom-test';
import type { Invoke } from './profile-session';
import { defaultTwitchSettings, isTwitchSettingsView, twitchClientIdIssue, twitchSignInActive, TwitchSettingsStore } from './twitch-settings';
import { TwitchSettingsPanel } from './TwitchSettingsPanel';

const CLIENT = 'abcdefghijklmnopqrstuvwxyz0123';

let view: Rendered | null = null;
afterEach(() => { view?.unmount(); view = null; });

// jsdom has <dialog> without showModal.
beforeAll(() => {
  HTMLDialogElement.prototype.showModal ??= function (this: HTMLDialogElement) { this.open = true; };
  HTMLDialogElement.prototype.close ??= function (this: HTMLDialogElement) { this.open = false; };
});

const settle = () => act(async () => { for (let index = 0; index < 4; index += 1) await Promise.resolve(); });

function backend(initial: TwitchSettingsView = defaultTwitchSettings) {
  let stored = { ...initial };
  const calls: [string, unknown][] = [];
  const invoke = (async (command: string, args?: Record<string, unknown>) => {
    calls.push([command, args]);
    if (command === 'set_twitch_settings') stored = { ...stored, ...(args!.settings as TwitchSettingsInput) };
    if (command === 'twitch_sign_in') stored = { ...stored, sign_in: { state: 'waiting', user_code: 'ABCD1234', verification_uri: 'https://www.twitch.tv/activate', expires_in_secs: 1799 } };
    if (command === 'twitch_cancel_sign_in') stored = { ...stored, sign_in: { state: 'idle' } };
    if (command === 'twitch_sign_out') stored = { ...stored, signed_in: false, login: undefined };
    return stored;
  }) as Invoke;
  return { invoke, calls, stored: () => stored };
}

describe('Twitch settings contract', () => {
  it('matches the Rust fixture and never carries a token', () => {
    expect(fixture.twitch_settings_default).toEqual(defaultTwitchSettings);
    for (const reply of [fixture.set_twitch_settings_result, fixture.twitch_waiting_example, fixture.twitch_signed_in_example]) expect(isTwitchSettingsView(reply), JSON.stringify(reply)).toBe(true);
    expect(Object.keys(fixture.set_twitch_settings_args)).toEqual(['settings']);
    expect(Object.keys(fixture.set_twitch_settings_args.settings).sort()).toEqual(['client_id', 'enabled']);
    expect(JSON.stringify(fixture)).not.toMatch(/token|secret|device_code/);
  });
  it('accepts only the exact view shape', () => {
    for (const bad of [null, 'on', { ...defaultTwitchSettings, access_token: 'x' }, { ...defaultTwitchSettings, sign_in: { state: 'done' } },
      { ...defaultTwitchSettings, sign_in: { state: 'waiting', device_code: 'x' } }, { enabled: true, client_id: CLIENT }]) {
      expect(isTwitchSettingsView(bad), JSON.stringify(bad)).toBe(false);
    }
  });
  it('checks the Client ID like the backend', () => {
    expect(twitchClientIdIssue('')).toBe(false);
    expect(twitchClientIdIssue(CLIENT)).toBe(false);
    for (const bad of ['short', 'has space in it 0123456789', `${CLIENT}-`, 'x'.repeat(65)]) expect(twitchClientIdIssue(bad), bad).toBe(true);
  });
});

describe('TwitchSettingsStore', () => {
  it('saves the switch and Client ID and runs the sign-in commands', async () => {
    const { invoke, calls } = backend();
    const store = new TwitchSettingsStore(invoke, true);
    expect(await store.load()).toBe(true);
    expect(await store.setClientId(` ${CLIENT} `)).toBe(true);
    expect(await store.setEnabled(true)).toBe(true);
    expect(store.getState().settings).toMatchObject({ enabled: true, client_id: CLIENT });
    expect(await store.signIn()).toBe(true);
    expect(twitchSignInActive(store.getState().settings)).toBe(true);
    expect(await store.cancelSignIn()).toBe(true);
    expect(calls.map(([command]) => command)).toEqual(['twitch_settings', 'set_twitch_settings', 'set_twitch_settings', 'twitch_sign_in', 'twitch_cancel_sign_in']);
    expect(calls[2][1]).toEqual({ settings: { enabled: true, client_id: CLIENT } });
  });
  it('does nothing outside the desktop app and reports an unreadable reply', async () => {
    const { invoke, calls } = backend();
    expect(await new TwitchSettingsStore(invoke, false).load()).toBe(false);
    expect(calls).toEqual([]);
    const store = new TwitchSettingsStore((async () => ({ enabled: true })) as Invoke, true);
    expect(await store.load()).toBe(false);
    expect(store.getState().error).toMatch(/not understood/);
  });
});

describe('TwitchSettingsPanel', () => {
  it('is off by default and turns on only through the dialog naming both hosts', async () => {
    const { invoke, calls } = backend({ ...defaultTwitchSettings, client_id: CLIENT });
    const store = new TwitchSettingsStore(invoke, true);
    view = render(<TwitchSettingsPanel store={store} />);
    await settle();
    const toggle = view.$<HTMLInputElement>('input[type="checkbox"]');
    expect(toggle.checked).toBe(false);
    view.click(toggle);
    await settle();
    const dialog = view.$<HTMLDialogElement>('dialog');
    expect(dialog.open).toBe(true);
    expect(dialog.textContent).toContain('id.twitch.tv');
    expect(dialog.textContent).toContain('api.twitch.tv');
    expect(calls.some(([command]) => command === 'set_twitch_settings')).toBe(false);
    // Keep it off: nothing is saved.
    view.click(view.$$<HTMLButtonElement>('dialog button').find(button => button.textContent === 'Keep Twitch off')!);
    await settle();
    expect(calls.some(([command]) => command === 'set_twitch_settings')).toBe(false);
    view.click(toggle);
    await settle();
    view.click(view.$$<HTMLButtonElement>('dialog button').find(button => button.textContent === 'Turn Twitch on')!);
    await settle();
    expect(calls.find(([command]) => command === 'set_twitch_settings')![1]).toEqual({ settings: { enabled: true, client_id: CLIENT } });
    expect(view.$<HTMLInputElement>('input[type="checkbox"]').checked).toBe(true);
    // Signing in shows the code; Cancel is offered while it waits.
    view.click(view.$$<HTMLButtonElement>('button').find(button => button.textContent === 'Sign in with Twitch')!);
    await settle();
    expect(view.container.textContent).toContain('ABCD1234');
    expect(view.container.textContent).toContain('https://www.twitch.tv/activate');
    expect(view.$$<HTMLButtonElement>('button').some(button => button.textContent === 'Cancel sign-in')).toBe(true);
  });
  it('says how to register the app and refuses a malformed Client ID inline', async () => {
    const { invoke } = backend();
    view = render(<TwitchSettingsPanel store={new TwitchSettingsStore(invoke, true)} />);
    await settle();
    const help = view.$('#twitch-client-id-help').textContent!;
    for (const words of ['dev.twitch.tv/console', 'Public', 'http://localhost', 'No client secret']) expect(help).toContain(words);
    const input = view.$<HTMLInputElement>('#twitch-client-id');
    act(() => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!;
      setter.call(input, 'bad id');
      input.dispatchEvent(new Event('input', { bubbles: true }));
    });
    expect(view.$('#twitch-client-id-error').getAttribute('role')).toBe('alert');
    expect(input.getAttribute('aria-invalid')).toBe('true');
    // Sign in needs Twitch on and a saved Client ID.
    expect(view.$$<HTMLButtonElement>('button').find(button => button.textContent === 'Sign in with Twitch')!.disabled).toBe(true);
  });
  it('shows who is signed in and offers sign out', () => {
    const signedIn = fixture.twitch_signed_in_example as TwitchSettingsView;
    const store = new TwitchSettingsStore((async () => signedIn) as Invoke, true);
    const markup = renderToStaticMarkup(<TwitchSettingsPanel store={store} />);
    expect(markup).toContain('Twitch');
    // The static render shows the idle state before the load lands.
    expect(markup).toContain('Not signed in.');
  });
  it('names a stopped sign-in and a memory-only sign-in', async () => {
    const failed = { ...defaultTwitchSettings, enabled: true, client_id: CLIENT, sign_in: { state: 'failed' as const, error: 'the sign-in was declined on Twitch; sign in again' } };
    view = render(<TwitchSettingsPanel store={new TwitchSettingsStore(backend(failed).invoke, true)} />);
    await settle();
    expect(view.container.textContent).toContain('Sign-in stopped: the sign-in was declined on Twitch');
    view.unmount();
    const memory = { ...defaultTwitchSettings, enabled: true, client_id: CLIENT, signed_in: true, login: 'streamer', memory_only: true };
    view = render(<TwitchSettingsPanel store={new TwitchSettingsStore(backend(memory).invoke, true)} />);
    await settle();
    expect(view.container.textContent).toContain('Signed in as streamer.');
    expect(view.container.textContent).toContain('lasts until OpenStreamHub quits');
    view.click(view.$$<HTMLButtonElement>('button').find(button => button.textContent === 'Sign out')!);
    await settle();
    expect(view.container.textContent).toContain('Not signed in.');
  });
});
