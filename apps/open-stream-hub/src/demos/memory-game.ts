import type { Tile } from './tictactoe-game';

// Memory match on the 15 keys, numbered row by row from the top left: 14 cards hold 7 pairs, and the last key shows
// the moves. Two cards turned face up stay up when they match; otherwise they turn back after a moment.
export const keyCount = 15;
export const cardCount = 14;
export const movesKey = 14;
export const pairCount = cardCount / 2;
// How long two cards that do not match stay face up.
export const mismatchMs = 900;

// Each pair has its own colour and symbol, so the cards differ by shape as well as by colour.
export const faces: readonly { symbol: string; colour: string }[] = [
  { symbol: '★', colour: '#f2b632' },
  { symbol: '♥', colour: '#e0475b' },
  { symbol: '♦', colour: '#3fa7e0' },
  { symbol: '♣', colour: '#4cbf6a' },
  { symbol: '♠', colour: '#9b7be0' },
  { symbol: '●', colour: '#ec8a3b' },
  { symbol: '▲', colour: '#3ec7c0' },
];

export interface Memory {
  // The face (an index into `faces`) on each card.
  deck: number[];
  matched: boolean[];
  // The cards face up that are not matched yet: none, one, or the two of a miss waiting to turn back.
  open: number[];
  moves: number;
}

// A shuffled deck: each face twice, in an order `random` decides (Fisher-Yates).
export function shuffle(random: () => number = Math.random): number[] {
  const deck = Array.from({ length: cardCount }, (_, card) => Math.floor(card / 2));
  for (let index = deck.length - 1; index > 0; index--) {
    const other = Math.min(index, Math.floor(random() * (index + 1)));
    [deck[index], deck[other]] = [deck[other], deck[index]];
  }
  return deck;
}

export const newMemory = (random: () => number = Math.random): Memory => ({ deck: shuffle(random), matched: Array.from({ length: cardCount }, () => false), open: [], moves: 0 });

export const won = (memory: Memory): boolean => memory.matched.every(Boolean);

// Whether two cards are face up and do not match, waiting to turn back.
export const missed = (memory: Memory): boolean => memory.open.length === 2;

// A press on a card. A matched card, an open card, the moves key, or any press while a miss waits changes nothing.
export function flip(memory: Memory, key: number): Memory {
  if (key < 0 || key >= cardCount || memory.matched[key] || memory.open.includes(key) || missed(memory) || won(memory)) return memory;
  if (memory.open.length === 0) return { ...memory, open: [key] };
  const [first] = memory.open;
  const moves = memory.moves + 1;
  if (memory.deck[first] === memory.deck[key]) {
    const matched = memory.matched.map((done, card) => done || card === first || card === key);
    return { ...memory, matched, open: [], moves };
  }
  return { ...memory, open: [first, key], moves };
}

// The two cards of a miss turn face down.
export const hide = (memory: Memory): Memory => missed(memory) ? { ...memory, open: [] } : memory;

export function memoryTiles(memory: Memory): Tile[] {
  const tiles: Tile[] = memory.deck.map((face, card) => {
    if (memory.matched[card]) return { tone: 'value', colour: faces[face].colour, text: faces[face].symbol };
    if (memory.open.includes(card)) return { tone: missed(memory) ? 'wrong' : 'last', text: faces[face].symbol };
    return { tone: 'button', text: '?' };
  });
  tiles.push(won(memory) ? { tone: 'action', text: 'Again' } : { tone: 'score', label: 'Moves', text: String(memory.moves) });
  return tiles;
}

export const bestKey = 'open-stream-hub.demo.memory-best';

// The fewest moves a game was won in, or 0 when none was.
export function readMemoryBest(storage: Pick<Storage, 'getItem'>): number {
  try {
    const value = Number(storage.getItem(bestKey));
    return Number.isInteger(value) && value >= pairCount ? value : 0;
  } catch { return 0; }
}

// Keeps the fewer of the stored best and `moves`. Returns the best now.
export function keepMemoryBest(storage: Pick<Storage, 'getItem' | 'setItem'>, moves: number): number {
  const before = readMemoryBest(storage);
  const best = before === 0 ? moves : Math.min(before, moves);
  try { storage.setItem(bestKey, String(best)); } catch { /* a convenience; keep working without it */ }
  return best;
}
