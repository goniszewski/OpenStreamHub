import { describe, expect, it } from 'vitest';
import { cardCount, faces, flip, hide, keepMemoryBest, memoryTiles, missed, movesKey, newMemory, readMemoryBest, shuffle, won } from './memory-game';
import type { Memory } from './memory-game';

// A deck in pair order: cards 0 and 1 match, 2 and 3, and so on.
const ordered = (): Memory => ({ deck: Array.from({ length: cardCount }, (_, card) => Math.floor(card / 2)), matched: Array.from({ length: cardCount }, () => false), open: [], moves: 0 });

const memoryStore = (value: string | null = null) => {
  let stored = value;
  return { getItem: () => stored, setItem: (_: string, next: string) => { stored = next; } };
};

describe('memory match', () => {
  it('deals each of the seven faces twice', () => {
    const deck = shuffle(() => 0.42);
    expect(deck).toHaveLength(14);
    for (let face = 0; face < faces.length; face++) expect(deck.filter(card => card === face)).toHaveLength(2);
    expect(newMemory(() => 0.1).matched.every(done => !done)).toBe(true);
  });

  it('keeps a matching pair face up and counts the move', () => {
    const one = flip(ordered(), 0);
    expect(one.open).toEqual([0]);
    const two = flip(one, 1);
    expect(two).toMatchObject({ open: [], moves: 1 });
    expect(two.matched.slice(0, 3)).toEqual([true, true, false]);
  });

  it('shows a miss until it is hidden, and ignores presses meanwhile', () => {
    const miss = flip(flip(ordered(), 0), 2);
    expect(missed(miss)).toBe(true);
    expect(miss.moves).toBe(1);
    expect(flip(miss, 5)).toBe(miss);
    expect(hide(miss).open).toEqual([]);
  });

  it('ignores the open card, a matched card and the moves key', () => {
    const one = flip(ordered(), 0);
    expect(flip(one, 0)).toBe(one);
    expect(flip(one, movesKey)).toBe(one);
    const pair = flip(one, 1);
    expect(flip(pair, 1)).toBe(pair);
  });

  it('is won once every pair is found', () => {
    let memory = ordered();
    for (let card = 0; card < cardCount; card += 2) memory = flip(flip(memory, card), card + 1);
    expect(won(memory)).toBe(true);
    expect(memory.moves).toBe(7);
    expect(memoryTiles(memory)[movesKey]).toMatchObject({ tone: 'action' });
  });

  it('draws hidden, open, missed and found cards differently', () => {
    const miss = flip(flip(flip(flip(ordered(), 0), 1), 2), 4);
    const tiles = memoryTiles(miss);
    expect(tiles).toHaveLength(15);
    expect(tiles[0]).toMatchObject({ tone: 'value', text: faces[0].symbol });
    expect(tiles[2]).toMatchObject({ tone: 'wrong', text: faces[1].symbol });
    expect(tiles[6]).toEqual({ tone: 'button', text: '?' });
    expect(tiles[movesKey]).toEqual({ tone: 'score', label: 'Moves', text: '2' });
    expect(memoryTiles(flip(ordered(), 3))[3]).toMatchObject({ tone: 'last' });
  });

  it('keeps the fewest moves as the best', () => {
    const store = memoryStore();
    expect(readMemoryBest(store)).toBe(0);
    expect(keepMemoryBest(store, 12)).toBe(12);
    expect(keepMemoryBest(store, 15)).toBe(12);
    expect(keepMemoryBest(store, 9)).toBe(9);
    expect(readMemoryBest(memoryStore('3'))).toBe(0);
  });
});
