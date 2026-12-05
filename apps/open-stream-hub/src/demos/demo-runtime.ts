import type { Invoke } from '../profile-session';
import type { Listen } from '../device-feed';
import { serviceIdFor } from '../service-runner';

// How long a demo waits for its module's run to be ready before it gives up.
export const readyTimeoutMs = 8000;

export type DemoPhase = 'idle' | 'starting' | 'running' | 'ending';
export interface DemoEnd { reason: 'user' | 'module-stopped' | 'failed'; error?: string }
// A turn of a knob, the dial or a roller, as the module reports it.
export type Turn = 'clockwise' | 'counter_clockwise' | 'right' | 'left' | 'up' | 'down';
const turns: readonly string[] = ['clockwise', 'counter_clockwise', 'right', 'left', 'up', 'down'];

export interface DemoRuntimeOptions {
  invoke: Invoke;
  listen: Listen;
  // The picture of one tile as a base64 PNG, or null when it cannot be drawn.
  render(tile: unknown): string | null;
  setTimeout?: (callback: () => void, ms: number) => unknown;
  clearTimeout?: (handle: unknown) => void;
}

// One demo at a time on one module. Its process reports on the `demo://` events, which the Run panel does not read.
// The module's own session lets go of it (the backend holds it for the demo), the demo
// runs as a run with no bindings in Test mode, key presses arrive as the run's event records, and pictures are
// drawn through its control channel. Ending hands the module back to its session.
export class DemoRuntime {
  private phase: DemoPhase = 'idle';
  private pathHex: string | null = null;
  private serviceId: string | null = null;
  private unlisten: (() => void)[] = [];
  private drawn = new Map<number, string>();
  private dialShown: string | null = null;
  private chain: Promise<unknown> = Promise.resolve();
  private onKey: (key: number) => void = () => {};
  private onTurn: (control: number, turn: Turn) => void = () => {};
  private onPosition: (control: number, percent: number) => void = () => {};
  private onEnd: (end: DemoEnd) => void = () => {};
  // Starts and their clean-ups run one after the other, so a start made right after a cancelled one (a page that
  // mounts twice) finds the module handed back first.
  private lifecycle: Promise<unknown> = Promise.resolve();
  private cancelStart: ((error: Error) => void) | null = null;
  // The start that is queued or in progress, so an end right behind it can cancel it.
  private pending: { cancelled: boolean } | null = null;

  constructor(private readonly options: DemoRuntimeOptions) {}

  getPhase() { return this.phase; }

  private second: DemoRuntime | null = null;

  // The runtime for a second module a demo holds beside this one (its turns, say). Always the same one, so a demo that
  // ends and starts again at once finds the second module handed back first, as with the first.
  another(): DemoRuntime { return this.second ??= new DemoRuntime(this.options); }

  // Runs one pass of the display speed test on the demo's module (the backend times every write), reporting progress as
  // it goes. Resolves with the pass's numbers.
  async speedPass<T>(pass: 'grid' | 'single', seconds: number, onProgress: (progress: unknown) => void): Promise<T> {
    if (this.phase !== 'running' || !this.serviceId) throw new Error('The demo is not running.');
    const stop = await this.options.listen('demo://speed', event => { const [, progress] = (event.payload as [unknown, unknown]) ?? []; onProgress(progress); });
    try { return await this.options.invoke<T>('demo_speed_pass', { serviceId: this.serviceId, pass, seconds }); }
    finally { stop(); }
  }

  cancelSpeed() { return this.options.invoke<void>('demo_speed_cancel'); }

  // Starts a demo on the module at `pathHex`. Resolves once the module is ready to draw on, or rejects (and leaves
  // everything as it was: the session has its module back).
  // A module the demo only reads (knobs, rollers, faders) is started with `drawn: false`: it has no software mode.
  // `onPosition` hears a fader's position, 0 (bottom) to 100 (top).
  async start(pathHex: string, onKey: (key: number) => void, onEnd: (end: DemoEnd) => void, onTurn?: (control: number, turn: Turn) => void, drawn = true, onPosition?: (control: number, percent: number) => void): Promise<void> {
    const request = { cancelled: false };
    this.pending = request;
    const previous = this.lifecycle;
    let release: () => void = () => {};
    this.lifecycle = new Promise<void>(resolve => { release = resolve; });
    await previous.catch(() => {});
    try {
      if (request.cancelled) throw new Error('The demo was cancelled.');
      await this.begin(pathHex, onKey, onEnd, onTurn, drawn, onPosition);
    } finally { if (this.pending === request) this.pending = null; release(); }
  }

  private async begin(pathHex: string, onKey: (key: number) => void, onEnd: (end: DemoEnd) => void, onTurn: ((control: number, turn: Turn) => void) | undefined, drawn: boolean, onPosition?: (control: number, percent: number) => void): Promise<void> {
    if (this.phase !== 'idle') throw new Error('A demo is already running.');
    this.phase = 'starting';
    this.pathHex = pathHex;
    this.serviceId = serviceIdFor(pathHex);
    this.onKey = onKey;
    this.onTurn = onTurn ?? (() => {});
    this.onPosition = onPosition ?? (() => {});
    this.onEnd = onEnd;
    this.drawn.clear();
    this.dialShown = null;
    const timers = { set: this.options.setTimeout ?? ((callback, ms) => setTimeout(callback, ms)), clear: this.options.clearTimeout ?? (handle => clearTimeout(handle as ReturnType<typeof setTimeout>)) };
    let ready: () => void = () => {};
    let failed: (error: Error) => void = () => {};
    const readiness = new Promise<void>((resolve, reject) => { ready = resolve; failed = reject; });
    readiness.catch(() => {});
    this.cancelStart = error => failed(error);
    const timeout = timers.set(() => failed(new Error('The module did not get ready for the demo.')), readyTimeoutMs);
    try {
      this.unlisten = await Promise.all([
        this.options.listen('demo://record', event => this.onRecord(event.payload, ready)),
        this.options.listen('demo://status', event => this.onStatus(event.payload, failed)),
      ]);
      await this.options.invoke<string>('demo_start', drawn ? { pathHex } : { pathHex, drawn });
      await readiness;
    } catch (reason) {
      timers.clear(timeout);
      this.cancelStart = null;
      await this.finish(false);
      throw reason instanceof Error ? reason : new Error(String(reason));
    }
    timers.clear(timeout);
    this.cancelStart = null;
    this.phase = 'running';
  }

  // Draws the tiles that differ from what the module shows, one key at a time.
  render(tiles: readonly unknown[]): Promise<void> {
    const drawing = this.chain.then(async () => {
      if (this.phase !== 'running' || !this.serviceId) return;
      for (const [key, tile] of tiles.entries()) {
        const image = this.options.render(tile);
        if (image === null || this.drawn.get(key) === image) continue;
        if (this.phase !== 'running') return;
        await this.options.invoke('demo_key_image', { serviceId: this.serviceId, key, imageBase64: image });
        this.drawn.set(key, image);
      }
    });
    this.chain = drawing.catch(() => {});
    return drawing;
  }

  // Draws a picture (a base64 PNG) on the dial's screen, for a demo that holds the dial as drawn. A picture the dial
  // already shows is not sent again.
  renderDial(image: string | null): Promise<void> {
    const drawing = this.chain.then(async () => {
      if (this.phase !== 'running' || !this.serviceId || image === null || this.dialShown === image) return;
      await this.options.invoke('demo_dial_image', { serviceId: this.serviceId, imageBase64: image });
      this.dialShown = image;
    });
    this.chain = drawing.catch(() => {});
    return drawing;
  }

  // Ends the demo and gives the module back.
  async end(reason: DemoEnd['reason'] = 'user', error?: string) {
    // A demo still starting is cancelled: its start gives the module back and rejects.
    if (this.pending && this.phase !== 'running') {
      this.pending.cancelled = true;
      this.cancelStart?.(new Error('The demo was cancelled.'));
      await this.lifecycle.catch(() => {});
      return;
    }
    if (this.phase !== 'running') return;
    // The end joins the starts' queue, so a start made while it is still handing the module back waits for it.
    const previous = this.lifecycle;
    let release: () => void = () => {};
    this.lifecycle = new Promise<void>(resolve => { release = resolve; });
    try {
      await previous.catch(() => {});
      await this.finish(true);
    } finally { release(); }
    this.onEnd({ reason, ...(error ? { error } : {}) });
  }

  private async finish(notify: boolean) {
    this.phase = 'ending';
    this.unlisten.forEach(stop => stop());
    this.unlisten = [];
    const pathHex = this.pathHex;
    try { if (pathHex) await this.options.invoke<void>('demo_end', { pathHex }); }
    finally {
      this.phase = 'idle';
      this.pathHex = null;
      this.serviceId = null;
      if (!notify) this.onEnd = () => {};
    }
  }

  private onRecord(payload: unknown, ready: () => void) {
    const { service_id: id, record } = (payload ?? {}) as { service_id?: unknown; record?: { type?: unknown; event?: { control?: unknown; gesture?: unknown; value?: unknown } } };
    if (id !== this.serviceId || !record) return;
    if (record.type === 'service_start') { ready(); return; }
    if (record.type !== 'event' || !record.event || !Number.isInteger(record.event.control) || this.phase !== 'running') return;
    const { control, gesture, value } = record.event as { control: number; gesture?: unknown; value?: { type?: unknown; raw?: unknown; maximum?: unknown } };
    if (gesture === 'pressed') this.onKey(control);
    else if (typeof gesture === 'string' && turns.includes(gesture)) this.onTurn(control, gesture as Turn);
    else if (gesture === 'position_changed' && value?.type === 'position' && typeof value.raw === 'number' && typeof value.maximum === 'number' && value.maximum > 0) {
      this.onPosition(control, Math.min(100, Math.max(0, Math.round(value.raw * 100 / value.maximum))));
    }
  }

  private onStatus(payload: unknown, failed: (error: Error) => void) {
    const { service_id: id, state, error } = (payload ?? {}) as { service_id?: unknown; state?: unknown; error?: unknown };
    if (id !== this.serviceId || (state !== 'exited' && state !== 'failed')) return;
    const message = typeof error === 'string' ? error : 'The module stopped answering.';
    if (this.phase === 'starting') failed(new Error(message));
    else if (this.phase === 'running') void this.end(state === 'failed' ? 'failed' : 'module-stopped', message);
  }
}
