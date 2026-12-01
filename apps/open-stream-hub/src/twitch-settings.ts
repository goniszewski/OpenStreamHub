import type { TwitchConnectionState, TwitchConnectionView, TwitchSettings, TwitchSettingsView, TwitchSignInPollView, TwitchSignInStatus, TwitchSignInView } from './contracts';
import { english } from './i18n-react';
import type { Invoke } from './profile-session';
import { errorMessage } from './ui-model';

// The Twitch setting for the twitch_* actions, built like the OBS and Streamlabs ones (obs-settings.ts,
// streamlabs-settings.ts). Rust stores the user's OWN application client id (src-tauri/src/twitch.rs, in
// <app data>/twitch-settings.json) — bring-your-own-app, no client id or secret ships with OpenStreamHub — and keeps
// the OAuth tokens in the macOS Keychain as one item. This store never holds the tokens: the device-code sign-in
// runs in the backend (twitch_sign_in_start / twitch_sign_in_poll) and every reply says only whether tokens are
// set. A run gets Twitch only while it is on, a client id is set and tokens are held.

export const defaultTwitchSettings: TwitchSettingsView = { settings: { enabled: false, client_id: '' }, tokens_set: false };

// Mirrors twitch_args in Rust: the masterhub-service flags a managed run started with `settings` gets. The client
// id is public (it goes in argv); the tokens never do (they follow on stdin).
export function twitchFlags(settings: TwitchSettingsView): string[] {
  if (!settings.settings.enabled || !settings.tokens_set || !settings.settings.client_id) return [];
  return ['--twitch-client-id', settings.settings.client_id, '--twitch-token-stdin'];
}

export function isTwitchSettingsView(value: unknown): value is TwitchSettingsView {
  if (!value || typeof value !== 'object') return false;
  const record = value as Record<string, unknown>;
  if (Object.keys(record).length !== 2 || typeof record.tokens_set !== 'boolean') return false;
  const settings = record.settings;
  if (!settings || typeof settings !== 'object') return false;
  const inner = settings as Record<string, unknown>;
  return Object.keys(inner).length === 2 && typeof inner.enabled === 'boolean' && typeof inner.client_id === 'string';
}

export const twitchConnectionLabels: Record<TwitchConnectionState, string> = {
  off: english('labels.connection.off'),
  client_id_needed: english('labels.connection.clientIdNeeded'),
  sign_in_needed: english('labels.connection.signInNeeded'),
  connected: english('labels.connection.connected'),
  token_refused: english('labels.connection.tokenRefused'),
  different_client: english('labels.connection.differentClient'),
  failed: english('labels.connection.failed'),
};

export function isTwitchConnectionView(value: unknown): value is TwitchConnectionView {
  if (!value || typeof value !== 'object') return false;
  const record = value as Record<string, unknown>;
  return Object.keys(record).length === 2 && typeof record.message === 'string' && typeof record.state === 'string' && record.state in twitchConnectionLabels;
}

export function isTwitchSignInView(value: unknown): value is TwitchSignInView {
  if (!value || typeof value !== 'object') return false;
  const record = value as Record<string, unknown>;
  return Object.keys(record).length === 4 && typeof record.user_code === 'string' && typeof record.verification_uri === 'string'
    && Number.isInteger(record.expires_in) && Number.isInteger(record.interval);
}

export const twitchSignInStatusLabels: Record<TwitchSignInStatus, string> = {
  pending: english('labels.signIn.pending'), slow_down: english('labels.signIn.slowDown'), denied: english('labels.signIn.denied'),
  expired: english('labels.signIn.expired'), cancelled: english('labels.signIn.cancelled'), done: english('labels.signIn.done'),
};

export function isTwitchSignInPollView(value: unknown): value is TwitchSignInPollView {
  if (!value || typeof value !== 'object') return false;
  const record = value as Record<string, unknown>;
  return Object.keys(record).length === 2 && typeof record.status === 'string' && record.status in twitchSignInStatusLabels
    && (record.expires_in === null || Number.isInteger(record.expires_in));
}

export interface TwitchSettingsState {
  desktop: boolean; loaded: boolean; busy: boolean; error: string | null;
  settings: TwitchSettingsView; connection: TwitchConnectionView | null; testing: boolean;
  signIn: TwitchSignInView | null; signInStatus: TwitchSignInStatus | null; signingIn: boolean;
}
export const idleTwitchSettingsState: TwitchSettingsState = {
  desktop: false, loaded: false, busy: false, error: null, settings: defaultTwitchSettings, connection: null, testing: false,
  signIn: null, signInStatus: null, signingIn: false,
};

export class TwitchSettingsStore {
  private state: TwitchSettingsState;
  private readonly listeners = new Set<() => void>();

  constructor(private readonly invoke: Invoke, desktop: boolean) {
    this.state = { ...idleTwitchSettingsState, desktop };
  }

  readonly subscribe = (listener: () => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };
  readonly getState = () => this.state;

  private set(patch: Partial<TwitchSettingsState>) {
    this.state = { ...this.state, ...patch };
    this.listeners.forEach(listener => listener());
  }

  // Until a reply arrives (or when it is unreadable), the shown value stays off.
  private async run(command: string, args?: Record<string, unknown>): Promise<boolean> {
    if (!this.state.desktop) return false;
    this.set({ busy: true });
    try {
      const settings = await this.invoke<unknown>(command, args);
      if (!isTwitchSettingsView(settings)) throw new Error('The Twitch settings reply was not understood.');
      // A changed switch, client id or token set makes the last test stale.
      this.set({ busy: false, loaded: true, error: null, settings, connection: null });
      return true;
    } catch (reason) {
      this.set({ busy: false, error: errorMessage(reason) });
      return false;
    }
  }

  private current(): TwitchSettings {
    const { enabled, client_id } = this.state.settings.settings;
    return { enabled, client_id };
  }

  load() { return this.run('twitch_settings'); }
  save(settings: TwitchSettings) { return this.run('set_twitch_settings', { settings }); }
  setEnabled(enabled: boolean) { return this.save({ ...this.current(), enabled }); }
  setClientId(client_id: string) { return this.save({ ...this.current(), client_id }); }
  // The webview never holds the tokens; this only forgets them (null) in the Keychain.
  forgetTokens() { return this.run('set_twitch_tokens', { tokens: null }); }
  // Cancels a sign-in in progress (the next poll answers 'cancelled').
  async cancelSignIn(): Promise<boolean> {
    const ok = await this.run('twitch_cancel_sign_in');
    if (ok) this.set({ signIn: null, signInStatus: 'cancelled' });
    return ok;
  }
  // Signs out: revokes the token at Twitch (best effort) and forgets it everywhere.
  signOut() { return this.run('twitch_sign_out'); }
  // Probes the saved client id and tokens (validate, refreshing once on a 401) and returns a state with a fix hint.
  async testConnection(): Promise<boolean> {
    if (!this.state.desktop || this.state.testing) return false;
    this.set({ testing: true });
    try {
      const connection = await this.invoke<unknown>('twitch_status');
      if (!isTwitchConnectionView(connection)) throw new Error('The Twitch connection reply was not understood.');
      this.set({ testing: false, connection });
      return true;
    } catch (reason) {
      this.set({ testing: false, error: errorMessage(reason) });
      return false;
    }
  }
  // Device-code sign-in, step one: the backend asks id.twitch.tv for a device code and answers with the code to type
  // and the verification URL. The device code itself stays in the backend.
  async signInStart(): Promise<TwitchSignInView | null> {
    if (!this.state.desktop || this.state.signingIn) return null;
    this.set({ signingIn: true, signInStatus: null });
    try {
      const signIn = await this.invoke<unknown>('twitch_sign_in_start');
      if (!isTwitchSignInView(signIn)) throw new Error('The Twitch sign-in reply was not understood.');
      this.set({ signingIn: false, signIn, signInStatus: 'pending', error: null });
      return signIn;
    } catch (reason) {
      this.set({ signingIn: false, error: errorMessage(reason) });
      return null;
    }
  }
  // Step two, once per call: pending / slow_down / denied / expired, or done (the tokens are in the Keychain now).
  async signInPoll(): Promise<TwitchSignInStatus | null> {
    if (!this.state.desktop || !this.state.signIn) return null;
    try {
      const poll = await this.invoke<unknown>('twitch_sign_in_poll');
      if (!isTwitchSignInPollView(poll)) throw new Error('The Twitch sign-in poll reply was not understood.');
      if (poll.status === 'done') {
        // Tokens are stored now: reload so tokens_set is true, and clear the sign-in state.
        await this.run('twitch_settings');
        this.set({ signIn: null, signInStatus: 'done' });
      } else if (poll.status === 'denied' || poll.status === 'expired') {
        this.set({ signIn: null, signInStatus: poll.status });
      } else {
        this.set({ signInStatus: poll.status });
      }
      return poll.status;
    } catch (reason) {
      this.set({ error: errorMessage(reason) });
      return null;
    }
  }
  // The category (game) names matching `query`, for the editor's category field (twitch_set_stream_info).
  async categories(query: string): Promise<string[] | null> {
    if (!this.state.desktop) return null;
    try {
      const names = await this.invoke<unknown>('twitch_categories', { query });
      if (!Array.isArray(names) || names.some(name => typeof name !== 'string')) throw new Error('The Twitch category reply was not understood.');
      return names as string[];
    } catch {
      return null;
    }
  }
  dismissError() { this.set({ error: null }); }
}
