import type { Tile } from './tictactoe-game';
import type { Turn } from './demo-runtime';

// A beat machine on the 15 keys, numbered row by row from the top left: three drum tracks of eight steps (eighth
// notes), four steps shown at a time.
//   columns 0 to 3, rows 0 to 2: kick, snare and hi-hat for the four steps of the page shown
//   column 4: play or stop, which page shows (steps 1 to 4 or 5 to 8), and the tempo
// A step that is on flashes white as it plays; steps that are off do not change, which keeps the key writes per
// step low. A fader module sets each track's volume (faders 1 to 3), the tempo (4) and the
// overall volume (5); a knob, roller or dial module turns the tempo.
export const keyCount = 15;
export const trackCount = 3;
export const stepCount = 8;
export const pageSteps = 4;
export const keys = { play: 4, page: 9, tempo: 14 } as const;
export const minTempo = 60;
export const maxTempo = 180;
export const tempoPresets = [80, 100, 120, 140, 160] as const;
export const tracks = ['kick', 'snare', 'hat'] as const;
export type Track = typeof tracks[number];
export const trackColours: Record<Track, string> = { kick: '#e0475b', snare: '#f2b632', hat: '#3fa7e0' };

export interface Beat {
  // pattern[track][step]
  pattern: boolean[][];
  page: number;
  playing: boolean;
  // The step sounding now, while playing.
  step: number | null;
  tempo: number;
  // Each track's volume, then the overall volume, 0 to 1.
  volumes: number[];
}

// A plain rock beat to start from: kick on 1 and 5, snare on 3 and 7, hi-hat on every step.
export const starterPattern = (): boolean[][] => [
  [true, false, false, false, true, false, false, false],
  [false, false, true, false, false, false, true, false],
  Array.from({ length: stepCount }, () => true),
];

export const newBeat = (pattern: boolean[][] = starterPattern()): Beat => ({ pattern, page: 0, playing: false, step: null, tempo: 120, volumes: [0.9, 0.8, 0.5, 0.8] });

const clampTempo = (tempo: number) => Math.min(maxTempo, Math.max(minTempo, Math.round(tempo)));

// Where a grid key is: its track and step on the page shown, or null for a control key.
export function cellOf(beat: Beat, key: number): { track: number; step: number } | null {
  const column = key % 5;
  const track = Math.floor(key / 5);
  if (column >= pageSteps || track >= trackCount) return null;
  return { track, step: beat.page * pageSteps + column };
}

export function toggle(beat: Beat, track: number, step: number): Beat {
  const pattern = beat.pattern.map((row, index) => index === track ? row.map((on, at) => at === step ? !on : on) : row);
  return { ...beat, pattern };
}

// The next tempo preset above the current one, back to the slowest after the fastest.
export const nextTempo = (tempo: number): number => tempoPresets.find(preset => preset > tempo) ?? tempoPresets[0];

export function press(beat: Beat, key: number): Beat {
  if (key === keys.play) return beat.playing ? { ...beat, playing: false, step: null } : { ...beat, playing: true };
  if (key === keys.page) return { ...beat, page: (beat.page + 1) % (stepCount / pageSteps) };
  if (key === keys.tempo) return { ...beat, tempo: nextTempo(beat.tempo) };
  const cell = cellOf(beat, key);
  return cell ? toggle(beat, cell.track, cell.step) : beat;
}

// A turn changes the tempo by 2 beats per minute: clockwise, right and up speed it up.
export function turnTempo(beat: Beat, gesture: Turn | string): Beat {
  const by = gesture === 'clockwise' || gesture === 'right' || gesture === 'up' ? 2
    : gesture === 'counter_clockwise' || gesture === 'left' || gesture === 'down' ? -2 : 0;
  const tempo = clampTempo(beat.tempo + by);
  return tempo === beat.tempo ? beat : { ...beat, tempo };
}

// A fader at `percent` (0 bottom, 100 top): faders 1 to 3 set the tracks' volumes, 4 the tempo, 5 the overall volume.
export function fader(beat: Beat, control: number, percent: number): Beat {
  const share = Math.min(100, Math.max(0, percent)) / 100;
  if (control === 3) {
    const tempo = clampTempo(minTempo + share * (maxTempo - minTempo));
    return tempo === beat.tempo ? beat : { ...beat, tempo };
  }
  const slot = control < trackCount ? control : control === 4 ? trackCount : -1;
  if (slot < 0 || beat.volumes[slot] === share) return beat;
  return { ...beat, volumes: beat.volumes.map((volume, index) => index === slot ? share : volume) };
}

// The step that sounds now.
export const at = (beat: Beat, step: number): Beat => beat.step === step ? beat : { ...beat, step };

// The length of one step (an eighth note) in seconds.
export const stepSeconds = (tempo: number): number => 30 / tempo;

// The steps due between `next` and `until` (seconds on the audio clock), each `length` apart: what a lookahead
// scheduler queues on each tick. Returns their times and the time of the step after them. Steps already more than
// `late` behind `now` are skipped and counted, not played: after the window was in the background, when the browser
// slows timers, the beat picks up where it should be instead of playing every missed step at once.
export function due(next: number, until: number, length: number, now = -Infinity, late = 0.05): { times: number[]; next: number; skipped: number } {
  let time = next;
  let skipped = 0;
  if (time < now - late) {
    skipped = Math.ceil((now - late - time) / length);
    time += skipped * length;
  }
  const times: number[] = [];
  while (time < until && times.length < 64) {
    times.push(time);
    time += length;
  }
  return { times, next: time, skipped };
}

// The tracks that sound on a step.
export const hits = (beat: Beat, step: number): Track[] => tracks.filter((_, track) => beat.pattern[track]?.[step]);

export function beatTiles(beat: Beat): Tile[] {
  const tiles: Tile[] = Array.from({ length: keyCount }, () => ({ tone: 'blank' }));
  for (let track = 0; track < trackCount; track++) {
    for (let column = 0; column < pageSteps; column++) {
      const step = beat.page * pageSteps + column;
      const on = beat.pattern[track][step];
      const now = beat.playing && beat.step === step;
      tiles[track * 5 + column] = on ? { tone: 'fill', colour: now ? '#fafafc' : trackColours[tracks[track]] }
        : { tone: 'empty' };
    }
  }
  tiles[keys.play] = beat.playing ? { tone: 'action', text: 'Stop' } : { tone: 'button', text: 'Play' };
  tiles[keys.page] = { tone: 'button', text: beat.page === 0 ? '1–4' : '5–8', sub: 'steps' };
  tiles[keys.tempo] = { tone: 'score', label: 'BPM', text: String(beat.tempo) };
  return tiles;
}

export const patternKey = 'open-stream-hub.demo.beat-pattern';

export function readPattern(storage: Pick<Storage, 'getItem'>): boolean[][] {
  try {
    const value: unknown = JSON.parse(storage.getItem(patternKey) ?? 'null');
    if (Array.isArray(value) && value.length === trackCount && value.every(row => Array.isArray(row) && row.length === stepCount && row.every(cell => typeof cell === 'boolean'))) return value as boolean[][];
  } catch { /* fall back to the starter beat */ }
  return starterPattern();
}

export function keepPattern(storage: Pick<Storage, 'setItem'>, pattern: boolean[][]) {
  try { storage.setItem(patternKey, JSON.stringify(pattern)); } catch { /* a convenience; keep working without it */ }
}
