import { describe, expect, it } from 'vitest';
import { begin, gapMs, keepSimonBest, keys, litMs, newSimon, nextRound, padOf, pads, pressPad, readSimonBest, round, roundDone, score, shown, simonTiles } from './simon-game';
import type { Simon } from './simon-game';

const store = (value: string | null = null) => {
  let stored = value;
  return { getItem: () => stored, setItem: (_: string, next: string) => { stored = next; } };
};
const playing = (sequence: number[], step = 0): Simon => ({ phase: 'input', sequence, step, wrong: null });

describe('simon says', () => {
  it('makes each of the first four columns one pad, and leaves the last column alone', () => {
    expect([0, 5, 10].map(padOf)).toEqual([0, 0, 0]);
    expect([3, 8, 13].map(padOf)).toEqual([3, 3, 3]);
    expect([keys.round, keys.best, keys.start, -1, 15].map(padOf)).toEqual([null, null, null, null, null]);
  });

  it('starts with one pad to show, then hands the turn over', () => {
    const game = begin(() => 0.6);
    expect(game).toMatchObject({ phase: 'showing', sequence: [2], step: 0 });
    expect(pressPad(game, 2)).toBe(game);
    expect(shown(game)).toMatchObject({ phase: 'input', step: 0 });
  });

  it('counts pads pressed back right, and adds one pad once the round is done', () => {
    const one = pressPad(playing([1, 3]), 1);
    expect(one.step).toBe(1);
    expect(roundDone(one)).toBe(false);
    expect(nextRound(one)).toBe(one);
    const two = pressPad(one, 3);
    expect(roundDone(two)).toBe(true);
    expect(score(two)).toBe(2);
    expect(pressPad(two, 0)).toBe(two);
    const next = nextRound(two, () => 0);
    expect(next).toMatchObject({ phase: 'showing', sequence: [1, 3, 0], step: 0 });
    expect(round(next)).toBe(3);
  });

  it('ends on a wrong pad and scores only the rounds completed', () => {
    const over = pressPad(playing([1, 3, 0], 1), 2);
    expect(over).toMatchObject({ phase: 'over', wrong: 2 });
    expect(score(over)).toBe(2);
    expect(pressPad(over, 0)).toBe(over);
    expect(score(newSimon())).toBe(0);
  });

  it('speeds up as rounds go on, but not past a floor', () => {
    expect(litMs(1)).toBe(520);
    expect(litMs(5)).toBeLessThan(litMs(1));
    expect(litMs(100)).toBe(220);
    expect(gapMs(100)).toBe(90);
  });

  it('lights all three keys of the lit pad and marks a wrong pad', () => {
    const tiles = simonTiles(playing([0]), 1, 4);
    expect([1, 6, 11].map(key => tiles[key].colour)).toEqual([pads[1].lit, pads[1].lit, pads[1].lit]);
    expect(tiles[0].colour).toBe(pads[0].dim);
    expect(tiles[5].text).toBe(pads[0].symbol);
    expect(tiles[keys.round]).toMatchObject({ label: 'Round', text: '1' });
    expect(tiles[keys.best]).toMatchObject({ label: 'Best', text: '4' });
    expect(tiles[keys.start]).toMatchObject({ text: 'Go' });
    expect(simonTiles(newSimon(), null, 0)[keys.start]).toMatchObject({ tone: 'action', text: 'Start' });
    const over = simonTiles(pressPad(playing([0]), 3), null, 0);
    expect([3, 8, 13].map(key => over[key].tone)).toEqual(['wrong', 'wrong', 'wrong']);
    expect(over[keys.start]).toMatchObject({ tone: 'action', text: 'Again' });
  });

  it('keeps the most rounds completed', () => {
    const storage = store();
    expect(readSimonBest(storage)).toBe(0);
    expect(keepSimonBest(storage, 5)).toBe(5);
    expect(keepSimonBest(storage, 3)).toBe(5);
    expect(readSimonBest(store('junk'))).toBe(0);
  });
});
