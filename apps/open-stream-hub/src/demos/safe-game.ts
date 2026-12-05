import type { Tile } from './tictactoe-game';
import type { Turn } from './demo-runtime';

// Safe-cracker on the 15 keys, numbered row by row from the top left. A combination lock with numbers 0 to 39:
// turn to each of the three numbers in turn and enter it. The bottom row warms up as the number nears the next one.
//   row 0: the three numbers entered so far, the tries, a new safe
//   row 1: -5, -1, the number the lock is on (press to enter it), +1, +5
//   row 2: how close the number is to the next one of the combination
// A dial, knob or roller module turns the lock too, and its press enters the number.
export const keyCount = 15;
export const numbers = 40;
export const codeLength = 3;
export const keys = { tries: 3, newSafe: 4, minusFive: 5, minusOne: 6, enter: 7, plusOne: 8, plusFive: 9 } as const;
const slotKeys = [0, 1, 2] as const;
const meterKeys = [10, 11, 12, 13, 14] as const;
// How long a wrong number shows before the lock resets.
export const wrongMs = 700;

export interface Safe {
  code: number[];
  // The numbers entered right so far.
  entered: number[];
  value: number;
  tries: number;
  // The number just entered wrongly, shown until it clears.
  wrong: number | null;
  open: boolean;
}

// A combination of three numbers, each different from the one before it (so turning is always needed).
export function combination(random: () => number = Math.random): number[] {
  const code: number[] = [];
  while (code.length < codeLength) {
    const next = Math.min(numbers - 1, Math.floor(random() * numbers));
    if (next !== code[code.length - 1]) code.push(next);
  }
  return code;
}

export const newSafe = (random: () => number = Math.random): Safe => ({ code: combination(random), entered: [], value: 0, tries: 0, wrong: null, open: false });

const wrap = (value: number) => ((value % numbers) + numbers) % numbers;

export const turn = (safe: Safe, by: number): Safe => safe.open || safe.wrong !== null || by === 0 ? safe : { ...safe, value: wrap(safe.value + by) };

// The way a module's turn moves the lock: clockwise, right and up count up.
export const turnStep = (gesture: Turn | string): number => gesture === 'clockwise' || gesture === 'right' || gesture === 'up' ? 1
  : gesture === 'counter_clockwise' || gesture === 'left' || gesture === 'down' ? -1 : 0;

// How far the lock is from the next number, the short way round.
export function distance(safe: Safe): number {
  if (safe.open) return 0;
  const gap = Math.abs(safe.value - safe.code[safe.entered.length]);
  return Math.min(gap, numbers - gap);
}

// How many of the five meter keys are lit: all on the number, none from 11 away.
export function warmth(safe: Safe): number {
  const away = distance(safe);
  return away === 0 ? 5 : away <= 1 ? 4 : away <= 3 ? 3 : away <= 6 ? 2 : away <= 10 ? 1 : 0;
}

// Enters the number the lock is on: right, it is kept (the third opens the safe); wrong, it shows and costs a try.
export function enter(safe: Safe): Safe {
  if (safe.open || safe.wrong !== null) return safe;
  if (safe.value !== safe.code[safe.entered.length]) return { ...safe, wrong: safe.value, tries: safe.tries + 1 };
  const entered = [...safe.entered, safe.value];
  return { ...safe, entered, open: entered.length === codeLength };
}

// After a wrong number the lock starts over from the first number.
export const reset = (safe: Safe): Safe => safe.wrong === null ? safe : { ...safe, wrong: null, entered: [] };

export function press(safe: Safe, key: number): Safe {
  if (key === keys.minusFive) return turn(safe, -5);
  if (key === keys.minusOne) return turn(safe, -1);
  if (key === keys.plusOne) return turn(safe, 1);
  if (key === keys.plusFive) return turn(safe, 5);
  if (key === keys.enter) return enter(safe);
  return safe;
}

const meterColours = ['#2f6fdf', '#4aa3c8', '#e0b23a', '#ec7a2f', '#e0473a'];

export function safeTiles(safe: Safe): Tile[] {
  const tiles: Tile[] = Array.from({ length: keyCount }, () => ({ tone: 'blank' }));
  slotKeys.forEach((key, slot) => {
    const entered = safe.entered[slot];
    tiles[key] = safe.wrong !== null && slot === safe.entered.length ? { tone: 'wrong', text: String(safe.wrong) }
      : entered !== undefined ? { tone: safe.open ? 'win' : 'o', text: String(entered) }
      : { tone: 'empty', text: '–' };
  });
  tiles[keys.tries] = { tone: 'score', label: 'Tries', text: String(safe.tries) };
  tiles[keys.newSafe] = { tone: safe.open ? 'action' : 'button', text: 'New', sub: 'safe' };
  tiles[keys.minusFive] = { tone: 'button', text: '−5' };
  tiles[keys.minusOne] = { tone: 'button', text: '−1' };
  tiles[keys.plusOne] = { tone: 'button', text: '+1' };
  tiles[keys.plusFive] = { tone: 'button', text: '+5' };
  tiles[keys.enter] = safe.open ? { tone: 'win', text: 'Open' } : { tone: 'value', colour: '#d8d8e0', text: String(safe.value) };
  const lit = warmth(safe);
  meterKeys.forEach((key, index) => {
    tiles[key] = safe.open ? { tone: 'fill', colour: '#2fae52' }
      : index < lit ? { tone: 'fill', colour: lit === 5 ? '#2fae52' : meterColours[index] } : { tone: 'empty' };
  });
  return tiles;
}

export const bestKey = 'open-stream-hub.demo.safe-best';

// The fastest opening in whole seconds, or 0 when none was.
export function readSafeBest(storage: Pick<Storage, 'getItem'>): number {
  try {
    const value = Number(storage.getItem(bestKey));
    return Number.isInteger(value) && value > 0 ? value : 0;
  } catch { return 0; }
}

export function keepSafeBest(storage: Pick<Storage, 'getItem' | 'setItem'>, seconds: number): number {
  const before = readSafeBest(storage);
  const best = before === 0 ? seconds : Math.min(before, seconds);
  try { storage.setItem(bestKey, String(best)); } catch { /* a convenience; keep working without it */ }
  return best;
}
