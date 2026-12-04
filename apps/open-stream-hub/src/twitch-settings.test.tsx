import { describe, expect, it } from 'vitest';
import { renderToStaticMarkup } from 'react-dom/server';
import fixture from '../fixtures/twitch-settings.json';
import type { TwitchSettings, TwitchSettingsView } from './contracts';
import { defaultTwitchSettings, isTwitchConnectionView, isTwitchSettingsView, isTwitchSignInPollView, isTwitchSignInView, twitchConnectionLabels, twitchFlags, twitchSignInStatusLabels, TwitchSettingsStore } from './twitch-settings';
import type { TwitchSettingsState } from './twitch-settings';
import { twitchClientIdHelp, twitchTokenNote, TwitchSettingsPanel } from './TwitchSettingsPanel';

const CLIENT_ID = 'abc123def456ghi789jkl012mno345pq';
const TOKENS = 'access-s3cret\nrefresh-s3cret';

describe('Twitch settings contract', () => {
  it('accepts the replies the backend serializes (the shared fixture), signed in or not', () => {
    for (const reply of [fixture.twitch_settings_default, fixture.set_twitch_settings_result,
      { ...fixture.set_twitch_settings_result, tokens_set: true, user_id: '1', login: 'someone' }]) {
      expect(isTwitchSettingsView(reply), JSON.stringify(reply)).toBe(true);
    }
    expect(isTwitchSignInView(fixture.twitch_sign_in_start_example)).toBe(true);
    expect(isTwitchSignInPollView(fixture.twitch_sign_in_poll_example)).toBe(true);
  });

  it('accepts only the exact settings reply shape', () => {
    expect(isTwitchSettingsView(defaultTwitchSettings)).toBe(true);
    expect(isTwitchSettingsView({ enabled: true, client_id: CLIENT_ID, tokens_set: true })).toBe(true);
    for (const bad of [null, 'on', {}, { settings: { enabled: true, client_id: CLIENT_ID } },
      { enabled: true, client_id: CLIENT_ID, tokens_set: 'yes' },
      { enabled: true, client_id: CLIENT_ID, tokens_set: true, token: 'x' },
      { enabled: true, client_id: CLIENT_ID, tokens_set: false, login: 1 }]) {
      expect(isTwitchSettingsView(bad), JSON.stringify(bad)).toBe(false);
    }
    expect(isTwitchConnectionView({ state: 'connected', message: 'ok' })).toBe(true);
    expect(isTwitchConnectionView({ state: 'signed_in', message: 'ok' })).toBe(false);
    expect(isTwitchConnectionView({ state: 'connected' })).toBe(false);
    expect(isTwitchSignInView({ user_code: 'ABCD-1234', verification_uri: 'https://www.twitch.tv/activate', expires_in: 600, interval: 5 })).toBe(true);
    expect(isTwitchSignInView({ user_code: 'ABCD-1234', verification_uri: 'https://www.twitch.tv/activate', expires_in: 600 })).toBe(false);
    expect(isTwitchSignInPollView({ status: 'done', expires_in: 3600 })).toBe(true);
    expect(isTwitchSignInPollView({ status: 'pending', expires_in: null })).toBe(true);
    expect(isTwitchSignInPollView({ status: 'done', expires_in: null })).toBe(true);
    expect(isTwitchSignInPollView({ status: 'waiting', expires_in: null })).toBe(false);
    expect(Object.keys(twitchConnectionLabels).sort()).toEqual(['client_id_needed', 'connected', 'different_client', 'failed', 'off', 'sign_in_needed', 'token_refused']);
    expect(Object.keys(twitchSignInStatusLabels).sort()).toEqual(['cancelled', 'denied', 'done', 'expired', 'pending', 'slow_down']);
  });
});

describe('Twitch flags', () => {
  it('mirror the Rust twitch_args rules: only when on with a client id and tokens, and never the tokens', () => {
    expect(twitchFlags(defaultTwitchSettings)).toEqual([]);
    expect(twitchFlags({ enabled: true, client_id: CLIENT_ID, tokens_set: false })).toEqual([]);
    expect(twitchFlags({ enabled: false, client_id: CLIENT_ID, tokens_set: true })).toEqual([]);
    expect(twitchFlags({ enabled: true, client_id: '', tokens_set: true })).toEqual([]);
    expect(twitchFlags({ enabled: true, client_id: CLIENT_ID, tokens_set: true }))
      .toEqual(['--twitch-client-id', CLIENT_ID, '--twitch-token-stdin']);
  });
});

describe('TwitchSettingsStore', () => {
  it('loads and saves the switch and client id, and forgets the tokens without ever holding them', async () => {
    const calls: [string, Record<string, unknown> | undefined][] = [];
    let stored: TwitchSettingsView = { enabled: false, client_id: '', tokens_set: false };
    const invoke = async <T,>(command: string, args?: Record<string, unknown>) => {
      calls.push([command, args]);
      if (command === 'set_twitch_settings') stored = { ...(args!.settings as TwitchSettings), tokens_set: stored.tokens_set };
      if (command === 'set_twitch_tokens') stored = { ...stored, tokens_set: args!.tokens === null ? false : true };
      return stored as T;
    };
    const store = new TwitchSettingsStore(invoke, true);
    expect(await store.load()).toBe(true);
    expect(await store.setEnabled(true)).toBe(true);
    expect(await store.setClientId(CLIENT_ID)).toBe(true);
    expect(store.getState().settings).toEqual({ enabled: true, client_id: CLIENT_ID, tokens_set: false });
    expect(await store.forgetTokens()).toBe(true);
    expect(store.getState().settings.tokens_set).toBe(false);
    expect(calls).toEqual([
      ['twitch_settings', undefined],
      ['set_twitch_settings', { settings: { enabled: true, client_id: '' } }],
      ['set_twitch_settings', { settings: { enabled: true, client_id: CLIENT_ID } }],
      ['set_twitch_tokens', { tokens: null }],
    ]);
    expect(JSON.stringify(store.getState())).not.toContain('s3cret');
    // The webview never sends tokens: the only token write is the forget (null).
    expect(calls.filter(([command]) => command === 'set_twitch_tokens').every(([, args]) => args!.tokens === null)).toBe(true);
  });

  it('runs the device-code sign-in: start shows the code and URL, poll reports done and reloads the settings', async () => {
    const replies: Record<string, unknown> = {
      twitch_settings: { enabled: true, client_id: CLIENT_ID, tokens_set: false },
      twitch_sign_in_start: { user_code: 'ABCD-1234', verification_uri: 'https://www.twitch.tv/activate', expires_in: 600, interval: 5 },
      twitch_sign_in_poll: { status: 'pending', expires_in: null },
    };
    const invoke = async <T,>(command: string) => {
      if (command === 'twitch_sign_in_poll' && store.getState().signInStatus === 'pending') replies.twitch_sign_in_poll = { status: 'done', expires_in: 3600 };
      if (command === 'twitch_settings' && (replies.twitch_sign_in_poll as { status: string }).status === 'done') replies.twitch_settings = { enabled: true, client_id: CLIENT_ID, tokens_set: true };
      return replies[command] as T;
    };
    const store = new TwitchSettingsStore(invoke, true);
    await store.setClientId(CLIENT_ID);
    const signIn = await store.signInStart();
    expect(signIn).toEqual(replies.twitch_sign_in_start);
    expect(store.getState().signInStatus).toBe('pending');
    // The device code never appears in any reply the store keeps.
    expect(JSON.stringify(store.getState())).not.toContain('device_code');
    expect(await store.signInPoll()).toBe('done');
    expect(store.getState().signIn).toBe(null);
    expect(store.getState().signInStatus).toBe('done');
    expect(store.getState().settings.tokens_set).toBe(true);
  });

  it('reports errors and unexpected replies without turning Twitch on', async () => {
    const failing = new TwitchSettingsStore(async () => { throw 'the Twitch settings file is unreadable'; }, true);
    expect(await failing.setEnabled(true)).toBe(false);
    expect(failing.getState().error).toContain('unreadable');
    expect(failing.getState().settings.enabled).toBe(false);
    const odd = new TwitchSettingsStore(async <T,>() => ({ enabled: true, tokens_set: true }) as T, true);
    expect(await odd.load()).toBe(false);
    const preview = new TwitchSettingsStore(async () => { throw new Error('must not be called'); }, false);
    expect(await preview.setClientId(CLIENT_ID)).toBe(false);
    expect(await preview.signInStart()).toBe(null);
    expect(await preview.categories('')).toBe(null);
  });

  it('asks for category names and rejects a non-list reply', async () => {
    const store = new TwitchSettingsStore(async <T,>(command: string, args?: Record<string, unknown>) => {
      if (command === 'twitch_categories') {
        expect(args).toEqual({ query: 'just' });
        return ['Just Chatting'] as T;
      }
      throw new Error('unexpected');
    }, true);
    expect(await store.categories('just')).toEqual(['Just Chatting']);
    const odd = new TwitchSettingsStore(async <T,>() => ({ nope: true }) as T, true);
    expect(await odd.categories('x')).toBe(null);
  });
});

function storeWith(patch: Partial<TwitchSettingsState>) {
  const store = new TwitchSettingsStore(async <T,>() => defaultTwitchSettings as T, true);
  (store as unknown as { state: TwitchSettingsState }).state = { ...store.getState(), loaded: true, ...patch };
  return store;
}

describe('TwitchSettingsPanel markup', () => {
  it('is off by default, asks for the user\'s own client id, and explains where the tokens live', () => {
    const markup = renderToStaticMarkup(<TwitchSettingsPanel store={storeWith({})} />);
    expect(markup).toMatch(/<input type="checkbox"(?![^>]*checked)[^>]*>Let Twitch actions act on your own Twitch channel/);
    expect(markup).toContain('<input id="twitch-client-id" type="text"');
    expect(markup).toContain('api.twitch.tv');
    expect(markup).toContain('Not signed in');
    expect(markup).toContain('macOS Keychain');
    expect(markup).toContain('dev.twitch.tv');
    expect(markup).toContain('Changes apply the next time a profile starts.');
    expect(twitchClientIdHelp).toContain('Client ID');
    expect(twitchTokenNote).toContain('Keychain');
    // No secret anywhere in the markup.
    expect(markup).not.toContain('s3cret');
    expect(markup).not.toContain(TOKENS);
  });
  it('says when a sign-in is held, shows the device code flow once started, and never shows tokens', () => {
    const markup = renderToStaticMarkup(<TwitchSettingsPanel store={storeWith({ settings: { enabled: true, client_id: CLIENT_ID, tokens_set: true } })} />);
    expect(markup).toContain('Signed in: the OAuth tokens are set');
    expect(markup).toMatch(/<button type="button" class="button compact">Sign out<\/button>/);
    expect(markup).toContain('>Test connection</button>');
    const signing = renderToStaticMarkup(<TwitchSettingsPanel store={storeWith({
      settings: { enabled: true, client_id: CLIENT_ID, tokens_set: false },
      signIn: { user_code: 'ABCD-1234', verification_uri: 'https://www.twitch.tv/activate', expires_in: 600, interval: 5 },
      signInStatus: 'pending',
    })} />);
    expect(signing).toContain('https://www.twitch.tv/activate');
    expect(signing).toContain('ABCD-1234');
    expect(signing).toContain('Waiting for you to activate');
    expect(signing).not.toContain('s3cret');
  });
  it('is disabled until loaded and in the browser preview, and shows errors', () => {
    expect(renderToStaticMarkup(<TwitchSettingsPanel store={storeWith({ loaded: false })} />)).toMatch(/<input type="checkbox"[^>]*disabled=""/);
    expect(renderToStaticMarkup(<TwitchSettingsPanel />)).toContain('Twitch needs the desktop app.');
    const failed = renderToStaticMarkup(<TwitchSettingsPanel store={storeWith({ error: 'the Twitch settings file is unreadable' })} />);
    expect(failed).toContain('role="alert"><span>the Twitch settings file is unreadable</span>');
  });
});

describe('Twitch connection test', () => {
  it('stores the backend verdict and drops it when a setting changes', async () => {
    let answer: unknown = { state: 'sign_in_needed', message: 'Client ID set. Choose “Sign in with Twitch”.' };
    const store = new TwitchSettingsStore(async <T,>(command: string) => {
      if (command === 'twitch_status') return answer as T;
      return { enabled: true, client_id: CLIENT_ID, tokens_set: false } as T;
    }, true);
    expect(await store.testConnection()).toBe(true);
    expect(store.getState().connection).toEqual(answer);
    answer = { state: 'connected', message: 'Signed in to Twitch.' };
    await store.testConnection();
    expect(store.getState().connection).toEqual(answer);
    await store.setEnabled(false);
    expect(store.getState().connection).toBe(null);
  });
});
