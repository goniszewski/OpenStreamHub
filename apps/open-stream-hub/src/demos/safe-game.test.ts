import { describe, expect, it } from 'vitest';
import { combination, distance, enter, keepSafeBest, keys, numbers, press, readSafeBest, reset, safeTiles, turn, turnStep, warmth } from './safe-game';
import type { Safe } from './safe-game';

const safe = (code = [5, 30, 12]): Safe => ({ code, entered: [], value: 0, tries: 0, wrong: null, open: false });

const store = () => {
  let stored: string | null = null;
  return { getItem: () => stored, setItem: (_: string, next: string) => { stored = next; } };
};

describe('safe-cracker', () => {
  it('makes a combination of three numbers that each differ from the one before', () => {
    const sequence = [0.1, 0.1, 0.5, 0.9];
    let index = 0;
    expect(combination(() => sequence[index++])).toEqual([4, 20, 36]);
  });

  it('turns round the dial both ways, by keys and by module turns', () => {
    expect(turn(safe(), -1).value).toBe(numbers - 1);
    expect(press(safe(), keys.plusFive).value).toBe(5);
    expect(press(press(safe(), keys.minusFive), keys.plusOne).value).toBe(36);
    expect(turnStep('clockwise')).toBe(1);
    expect(turnStep('left')).toBe(-1);
    expect(turnStep('pressed')).toBe(0);
  });

  it('warms up as the number nears the next one, the short way round', () => {
    expect(distance({ ...safe([38, 1, 2]), value: 1 })).toBe(3);
    expect(warmth({ ...safe(), value: 5 })).toBe(5);
    expect(warmth({ ...safe(), value: 6 })).toBe(4);
    expect(warmth({ ...safe(), value: 25 })).toBe(0);
  });

  it('keeps a right number and opens on the third', () => {
    let lock = enter({ ...safe(), value: 5 });
    expect(lock.entered).toEqual([5]);
    lock = enter(turn(lock, 25));
    lock = enter(turn(lock, -18));
    expect(lock).toMatchObject({ open: true, entered: [5, 30, 12], tries: 0 });
    expect(turn(lock, 1)).toBe(lock);
    expect(safeTiles(lock)[keys.enter]).toMatchObject({ tone: 'win' });
  });

  it('shows a wrong number, counts the try, then starts over', () => {
    const right = enter({ ...safe(), value: 5 });
    const wrong = enter(turn(right, 3));
    expect(wrong).toMatchObject({ wrong: 8, tries: 1, entered: [5] });
    expect(safeTiles(wrong)[1]).toEqual({ tone: 'wrong', text: '8' });
    expect(turn(wrong, 1)).toBe(wrong);
    expect(reset(wrong)).toMatchObject({ wrong: null, entered: [] });
  });

  it('draws the slots, the number, the controls and the meter', () => {
    const tiles = safeTiles({ ...safe(), value: 6 });
    expect(tiles).toHaveLength(15);
    expect(tiles[0]).toEqual({ tone: 'empty', text: '–' });
    expect(tiles[keys.enter]).toMatchObject({ tone: 'value', text: '6' });
    expect(tiles[keys.tries]).toEqual({ tone: 'score', label: 'Tries', text: '0' });
    expect(tiles.slice(10).filter(tile => tile.tone === 'fill')).toHaveLength(4);
  });

  it('keeps the fastest opening', () => {
    const storage = store();
    expect(readSafeBest(storage)).toBe(0);
    expect(keepSafeBest(storage, 40)).toBe(40);
    expect(keepSafeBest(storage, 55)).toBe(40);
    expect(keepSafeBest(storage, 21)).toBe(21);
  });
});
