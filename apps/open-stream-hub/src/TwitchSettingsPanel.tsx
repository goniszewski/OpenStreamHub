import { useEffect, useState, useSyncExternalStore } from 'react';
import { X } from 'lucide-react';
import { appliesNote } from './DisplaySettingsPanel';
import { idleTwitchSettingsState, twitchConnectionLabels, twitchSignInStatusLabels } from './twitch-settings';
import type { TwitchSettingsStore } from './twitch-settings';
import { idleServiceState, isActiveRun } from './service-runner';
import type { ServiceStoreState } from './service-runner';

export const twitchStatusIntervalMs = 10_000;
const noopSubscribe = () => () => {};
const idle = () => idleTwitchSettingsState;
const idleRunner = () => idleServiceState;

export const twitchClientIdHelp = 'At dev.twitch.tv/console, register your own application with Client Type set to Public (Twitch requires an HTTPS redirect URL, such as https://localhost; the sign-in never uses it) and paste its Client ID here. No client secret is used, and OpenStreamHub ships no Twitch app of its own.';
export const twitchTokenNote = 'Signing in opens Twitch in your browser, where you approve the code shown here. It asks permission to send chat messages, clear chat, change chat settings and Shield Mode, play ads, change the stream title and category, add stream markers and create clips. The OAuth tokens it returns are kept in your macOS Keychain only: never saved to a file, a profile, logs or diagnostics, never shown again here, and passed to the background helper privately over stdin, not as a command-line argument.';

// Settings panel for the Twitch actions (twitch_*): the user's own Twitch application Client ID and the device-code
// sign-in whose tokens live in the Keychain. Off by default; laid out like ObsSettingsPanel and
// StreamlabsSettingsPanel. The webview never holds the tokens: it only sees whether they are set.
export function TwitchSettingsPanel({ store, runner }: { store?: TwitchSettingsStore; runner?: { subscribe(listener: () => void): () => void; getState(): ServiceStoreState } }) {
  const state = useSyncExternalStore(store?.subscribe ?? noopSubscribe, store?.getState ?? idle, store?.getState ?? idle);
  const runs = useSyncExternalStore(runner?.subscribe ?? noopSubscribe, runner?.getState ?? idleRunner, runner?.getState ?? idleRunner).runs;
  const activeRuns = Object.values(runs).filter(isActiveRun).length;
  // Only the field's own text; saved as soon as it is handed to the backend.
  const [clientId, setClientId] = useState('');
  useEffect(() => { if (store && state.desktop && !state.loaded) void store.load(); }, [store, state.desktop, state.loaded]);
  useEffect(() => { if (state.loaded) setClientId(state.settings.client_id); }, [state.loaded, state.settings.client_id]);
  // Re-test while the panel is open so the chip follows the sign-in state.
  useEffect(() => {
    if (!store || !state.desktop || !state.loaded || !state.settings.enabled) return;
    void store.testConnection();
    const timer = setInterval(() => { void store.testConnection(); }, twitchStatusIntervalMs);
    return () => clearInterval(timer);
  }, [store, state.desktop, state.loaded, state.settings]);
  // Poll the device-code sign-in while one is in progress.
  useEffect(() => {
    if (!store || !state.signIn || (state.signInStatus !== 'pending' && state.signInStatus !== 'slow_down')) return;
    const timer = setInterval(() => { void store.signInPoll(); }, Math.max(state.signIn.interval, 5) * 1000);
    return () => clearInterval(timer);
  }, [store, state.signIn, state.signInStatus]);
  const off = !store || !state.desktop || state.busy || !state.loaded;
  const { enabled, client_id: savedClientId } = state.settings;
  const { tokens_set: tokensSet, login } = state.settings;
  const submitClientId = () => {
    const value = clientId.trim();
    if (value && value !== savedClientId) void store?.setClientId(value);
  };

  return <section className="panel obs-settings-panel twitch-settings-panel" aria-labelledby="twitch-settings-title">
    <h2 id="twitch-settings-title">Twitch</h2>
    <label className="setting-toggle"><input type="checkbox" checked={enabled} disabled={off} aria-describedby="twitch-settings-applies" onChange={event => { void store?.setEnabled(event.target.checked); }} />Let Twitch actions act on your own Twitch channel</label>
    <p className="fine-print">Each action sends one request to Twitch over the internet (api.twitch.tv, signed in through id.twitch.tv) for the channel you sign in to below — for example post a chat message, toggle slow mode, play an ad or set the stream title. Your own channel only; nothing can act on another channel. Off by default.</p>
    <form className="obs-password-form" onSubmit={event => { event.preventDefault(); submitClientId(); }}>
      <label htmlFor="twitch-client-id">Application Client ID</label>
      <input id="twitch-client-id" type="text" autoComplete="off" spellCheck={false} value={clientId} disabled={off} aria-describedby="twitch-client-id-note" placeholder={savedClientId || 'From dev.twitch.tv'} onChange={event => setClientId(event.target.value)} onBlur={submitClientId} />
      <div className="settings-actions">
        <button type="submit" className="button compact" disabled={off || clientId.trim() === '' || clientId.trim() === savedClientId}>Save Client ID</button>
      </div>
      <p id="twitch-client-id-note" className="fine-print" role="note">{twitchClientIdHelp}</p>
    </form>
    <div className="settings-actions">
      {state.signIn
        ? <button type="button" className="button compact" disabled={off} onClick={() => { void store?.cancelSignIn(); }}>Cancel sign-in</button>
        : <button type="button" className="button compact" disabled={off || savedClientId === '' || state.signingIn} onClick={() => { void store?.signInStart(); }}>Sign in with Twitch</button>}
      <button type="button" className="button compact" disabled={off || !tokensSet} onClick={() => { void store?.signOut(); }}>Sign out</button>
      {enabled && <button type="button" className="button compact" disabled={off || state.testing} onClick={() => { void store?.testConnection(); }}>{state.testing ? 'Testing…' : 'Test connection'}</button>}
    </div>
    {enabled && <div className="obs-status-row twitch-connection" role="status">
      <span className={`obs-chip obs-chip-${state.connection?.state ?? 'unknown'}`}>{state.connection ? twitchConnectionLabels[state.connection.state] : 'Checking…'}</span>
      <span className="fine-print">{state.connection?.message ?? ''}</span>
    </div>}
    {state.signIn && <div className="obs-status-row" role="status">
      <p className="fine-print">Approve the sign-in in your browser. If it did not open, go to <code>{state.signIn.verification_uri}</code>. The code is <code>{state.signIn.user_code}</code> (it expires in about {Math.max(1, Math.round(state.signIn.expires_in / 60))} minutes). {state.signInStatus ? twitchSignInStatusLabels[state.signInStatus] : ''}</p>
    </div>}
    <p className="fine-print" role="note">{tokensSet ? `Signed in${login ? ` as ${login}` : ''}: the OAuth tokens are set and kept in your macOS Keychain. ` : 'Not signed in; the Twitch actions need a sign-in. '}{twitchTokenNote}</p>
    <p id="twitch-settings-applies" className="fine-print" role="status">{appliesNote(activeRuns)}</p>
    {!state.desktop && <p className="fine-print">Twitch needs the desktop app.</p>}
    {state.error && <div className="service-failure" role="alert"><span>{state.error}</span><button type="button" className="icon-button" aria-label="Dismiss Twitch settings error" onClick={() => store?.dismissError()}><X size={15} /></button></div>}
  </section>;
}
