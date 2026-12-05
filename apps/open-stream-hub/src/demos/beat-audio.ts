import type { Track } from './beat-game';

// The drum sounds of the beat machine, made with Web Audio: no samples to ship. Each sound is scheduled at a time on
// the audio clock, so the beat keeps time however slowly the keys redraw.
export interface DrumKit {
  readonly now: number;
  // Whether sound can play: a context the browser holds back until a click is 'suspended'.
  readonly running: boolean;
  resume(): Promise<void>;
  play(track: Track, time: number, volume: number): void;
  close(): void;
}

type Context = AudioContext;

export function createDrumKit(make: () => Context | null = () => typeof AudioContext === 'undefined' ? null : new AudioContext()): DrumKit | null {
  const context = make();
  if (!context) return null;
  let noise: AudioBuffer | null = null;
  // Half a second of white noise, shared by the snare and the hi-hat.
  const noiseBuffer = () => {
    if (noise) return noise;
    const buffer = context.createBuffer(1, Math.floor(context.sampleRate / 2), context.sampleRate);
    const data = buffer.getChannelData(0);
    for (let index = 0; index < data.length; index++) data[index] = Math.random() * 2 - 1;
    noise = buffer;
    return buffer;
  };
  const envelope = (time: number, peak: number, decay: number) => {
    const gain = context.createGain();
    gain.gain.setValueAtTime(Math.max(0.0001, peak), time);
    gain.gain.exponentialRampToValueAtTime(0.0001, time + decay);
    gain.connect(context.destination);
    return gain;
  };
  const noiseBurst = (time: number, volume: number, decay: number, filter: BiquadFilterType, frequency: number) => {
    const source = context.createBufferSource();
    source.buffer = noiseBuffer();
    const shape = context.createBiquadFilter();
    shape.type = filter;
    shape.frequency.value = frequency;
    source.connect(shape).connect(envelope(time, volume, decay));
    source.start(time);
    source.stop(time + decay + 0.02);
  };
  const tone = (time: number, volume: number, decay: number, from: number, to: number) => {
    const oscillator = context.createOscillator();
    oscillator.frequency.setValueAtTime(from, time);
    oscillator.frequency.exponentialRampToValueAtTime(to, time + decay);
    oscillator.connect(envelope(time, volume, decay));
    oscillator.start(time);
    oscillator.stop(time + decay + 0.02);
  };
  return {
    get now() { return context.currentTime; },
    get running() { return context.state === 'running'; },
    resume: () => context.resume(),
    play(track, time, volume) {
      if (volume <= 0) return;
      if (track === 'kick') tone(time, volume, 0.35, 150, 45);
      else if (track === 'snare') { noiseBurst(time, volume * 0.7, 0.18, 'highpass', 1200); tone(time, volume * 0.4, 0.1, 220, 160); }
      else noiseBurst(time, volume * 0.5, 0.05, 'highpass', 7000);
    },
    close() { void context.close().catch(() => {}); },
  };
}
