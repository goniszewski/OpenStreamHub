// The pads' notes for Simon says, made with Web Audio: a soft square wave per pad, no samples to ship.
export interface Tones {
  readonly running: boolean;
  resume(): Promise<void>;
  // Plays `frequency` for `ms`, starting now.
  play(frequency: number, ms: number): void;
  // A low buzz for a wrong pad.
  buzz(): void;
  close(): void;
}

export function createTones(make: () => AudioContext | null = () => typeof AudioContext === 'undefined' ? null : new AudioContext()): Tones | null {
  const context = make();
  if (!context) return null;
  const note = (frequency: number, seconds: number, type: OscillatorType, volume: number) => {
    const time = context.currentTime;
    const oscillator = context.createOscillator();
    oscillator.type = type;
    oscillator.frequency.setValueAtTime(frequency, time);
    const gain = context.createGain();
    // A short fade in and out, so the note does not click.
    gain.gain.setValueAtTime(0.0001, time);
    gain.gain.exponentialRampToValueAtTime(volume, time + 0.015);
    gain.gain.setValueAtTime(volume, time + Math.max(0.02, seconds - 0.04));
    gain.gain.exponentialRampToValueAtTime(0.0001, time + seconds);
    oscillator.connect(gain).connect(context.destination);
    oscillator.start(time);
    oscillator.stop(time + seconds + 0.02);
  };
  return {
    get running() { return context.state === 'running'; },
    resume: () => context.resume(),
    play: (frequency, ms) => note(frequency, Math.max(0.06, ms / 1000), 'square', 0.08),
    buzz: () => note(110, 0.5, 'sawtooth', 0.1),
    close() { void context.close().catch(() => {}); },
  };
}

export const silentTones = (): Tones => ({ running: true, resume: async () => {}, play: () => {}, buzz: () => {}, close: () => {} });
