import type { Tile } from './tictactoe-game';

// Simon says on the 15 keys, numbered row by row from the top left. The first four columns are four pads, each three
// keys tall, that light up together; the last column shows the round, the best round, and the Start key. The game
// lights a sequence of pads, one longer each round, and the player presses them back in the same order.
export const keyCount = 15;
export const padCount = 4;
export const keys = { round: 4, best: 9, start: 14 } as const;

// Each pad has its own colour, symbol and note, so the pads differ by shape and by sound as well as by colour.
export const pads: readonly { symbol: string; lit: string; dim: string; frequency: number }[] = [
  { symbol: '▲', lit: '#4cff7a', dim: '#123d1f', frequency: 659.25 },
  { symbol: '●', lit: '#ff5a6e', dim: '#3d1218', frequency: 554.37 },
  { symbol: '■', lit: '#ffd84a', dim: '#3d3310', frequency: 440 },
  { symbol: '◆', lit: '#4ab8ff', dim: '#10283d', frequency: 329.63 },
];

// The pad a key belongs to, or null for a key of the last column.
export const padOf = (key: number): number | null => key >= 0 && key < keyCount && key % 5 < padCount ? key % 5 : null;

// How long a pad stays lit while the game shows the sequence, and the dark gap after it: quicker as rounds go on.
export const litMs = (round: number) => Math.max(220, 520 - 20 * Math.max(0, round - 1));
export const gapMs = (round: number) => Math.max(90, 200 - 8 * Math.max(0, round - 1));
// How long a pad the player presses stays lit.
export const pressMs = 180;
// The pause between a round done and the next one starting.
export const nextRoundMs = 700;

// ready: waiting for Start. showing: the game lights the sequence; presses do nothing. input: the player repeats it.
// over: a wrong pad; the sequence stays, so the round reached shows until Start.
export type SimonPhase = 'ready' | 'showing' | 'input' | 'over';

export interface Simon {
  phase: SimonPhase;
  sequence: number[];
  // How many pads of the sequence the player has pressed back right this round.
  step: number;
  // The wrong pad pressed, when the game is over.
  wrong: number | null;
}

export const newSimon = (): Simon => ({ phase: 'ready', sequence: [], step: 0, wrong: null });

const randomPad = (random: () => number) => Math.min(padCount - 1, Math.floor(random() * padCount));

// A new game: one pad to show.
export const begin = (random: () => number = Math.random): Simon => ({ phase: 'showing', sequence: [randomPad(random)], step: 0, wrong: null });

// The round being played: the sequence's length.
export const round = (simon: Simon) => simon.sequence.length;

// The rounds completed: in a game that is over, the round reached less the one that went wrong.
export const score = (simon: Simon) => Math.max(0, roundDone(simon) ? round(simon) : round(simon) - 1);

// The game has shown the whole sequence: the player's turn.
export const shown = (simon: Simon): Simon => simon.phase === 'showing' ? { ...simon, phase: 'input', step: 0 } : simon;

// Whether the player has pressed the whole sequence back, so the next round is due.
export const roundDone = (simon: Simon) => simon.phase === 'input' && simon.step === simon.sequence.length;

// The next round: the same sequence and one pad more.
export const nextRound = (simon: Simon, random: () => number = Math.random): Simon =>
  roundDone(simon) ? { phase: 'showing', sequence: [...simon.sequence, randomPad(random)], step: 0, wrong: null } : simon;

// A press on a pad while it is the player's turn. Any other press, or one after the whole sequence, changes nothing.
export function pressPad(simon: Simon, pad: number): Simon {
  if (simon.phase !== 'input' || roundDone(simon) || pad < 0 || pad >= padCount) return simon;
  if (simon.sequence[simon.step] === pad) return { ...simon, step: simon.step + 1 };
  return { ...simon, phase: 'over', wrong: pad };
}

// The keys: each pad's three keys lit or dim (the pad `lit` is lit), and the last column.
export function simonTiles(simon: Simon, lit: number | null, best: number): Tile[] {
  return Array.from({ length: keyCount }, (_, key): Tile => {
    const pad = padOf(key);
    if (pad !== null) {
      const wrong = simon.phase === 'over' && simon.wrong === pad;
      if (wrong) return { tone: 'wrong', text: '✕' };
      return { tone: 'value', colour: lit === pad ? pads[pad].lit : pads[pad].dim, text: key === pad + 5 ? pads[pad].symbol : '' };
    }
    if (key === keys.round) return { tone: 'score', label: 'Round', text: String(round(simon)) };
    if (key === keys.best) return { tone: 'score', label: 'Best', text: String(best) };
    if (simon.phase === 'ready') return { tone: 'action', text: 'Start' };
    if (simon.phase === 'over') return { tone: 'action', text: 'Again' };
    return { tone: 'label', text: simon.phase === 'showing' ? 'Watch' : 'Go' };
  });
}

export const bestKey = 'open-stream-hub.demo.simon-best';

// The most rounds completed in one game, or 0.
export function readSimonBest(storage: Pick<Storage, 'getItem'>): number {
  try {
    const value = Number(storage.getItem(bestKey));
    return Number.isInteger(value) && value > 0 ? value : 0;
  } catch { return 0; }
}

// Keeps the more of the stored best and `rounds`. Returns the best now.
export function keepSimonBest(storage: Pick<Storage, 'getItem' | 'setItem'>, rounds: number): number {
  const best = Math.max(readSimonBest(storage), rounds);
  try { storage.setItem(bestKey, String(best)); } catch { /* a convenience; keep working without it */ }
  return best;
}
