import { useSyncExternalStore } from 'react';
import type { ObsNameList, TwitchConnectionView } from './contracts';
import { isTwitchConnectionView } from './twitch-settings';
import type { Invoke } from './profile-session';
import { errorMessage } from './ui-model';

// What Twitch currently has, for the Twitch editor: the connection status (twitch_status) and the category (game)
// names a twitch_set_stream_info can offer (twitch_categories, asked with the field's current text when its
// choices open). Like the OBS and Streamlabs listings, typing always works; the list only offers choices. The
// backend reaches api.twitch.tv / id.twitch.tv with the saved client id and Keychain tokens, which never reach
// this side.

export interface TwitchCatalogState {
  desktop: boolean;
  status: 'idle' | 'loading' | 'ready' | 'failed';
  connection: TwitchConnectionView | null;
  names: string[] | null;
  error: string | null;
}

export interface TwitchCatalogView extends TwitchCatalogState {
  // Null until a list has loaded: the category field is a plain input then, exactly like the OBS ones without a catalog.
  categories: ObsNameList | null;
  refresh(): void;
  search(query: string): void;
}

const idle: TwitchCatalogState = { desktop: false, status: 'idle', connection: null, names: null, error: null };

export class TwitchCatalogStore {
  private state: TwitchCatalogState;
  private readonly listeners = new Set<() => void>();

  constructor(private readonly invoke: Invoke, desktop: boolean) {
    this.state = { ...idle, desktop };
  }

  readonly subscribe = (listener: () => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };
  readonly getState = () => this.state;

  private set(patch: Partial<TwitchCatalogState>) {
    this.state = { ...this.state, ...patch };
    this.listeners.forEach(listener => listener());
  }

  private async ask(command: string, args?: Record<string, unknown>): Promise<unknown> {
    return this.invoke<unknown>(command, args);
  }

  // Refresh: the connection status plus the category list for an empty query.
  refresh = () => {
    if (!this.state.desktop || this.state.status === 'loading') return;
    this.set({ status: 'loading', error: null });
    void (async () => {
      try {
        const connection = await this.ask('twitch_status');
        if (!isTwitchConnectionView(connection)) throw new Error('The Twitch connection reply was not understood.');
        const names = await this.ask('twitch_categories', { query: '' });
        if (!Array.isArray(names) || names.some(name => typeof name !== 'string')) throw new Error('The Twitch category reply was not understood.');
        this.set({ status: 'ready', connection, names: names as string[], error: null });
      } catch (reason) {
        this.set({ status: 'failed', error: errorMessage(reason) });
      }
    })();
  };

  // The category field's choices for its current text.
  search = (query: string) => {
    if (!this.state.desktop) return;
    void (async () => {
      try {
        const names = await this.ask('twitch_categories', { query });
        if (!Array.isArray(names) || names.some(name => typeof name !== 'string')) throw new Error('The Twitch category reply was not understood.');
        this.set({ status: 'ready', names: names as string[], error: null });
      } catch (reason) {
        this.set({ status: 'failed', error: errorMessage(reason) });
      }
    })();
  };
}

export function useTwitchCatalog(store: TwitchCatalogStore | undefined): TwitchCatalogView | undefined {
  const state = useSyncExternalStore(store?.subscribe ?? (() => () => {}), store?.getState ?? (() => idle), store?.getState ?? (() => idle));
  if (!store) return undefined;
  const categories: ObsNameList | null = state.names !== null ? { status: 'ready', names: state.names } : null;
  return { ...state, categories, refresh: store.refresh, search: store.search };
}
