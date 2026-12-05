import { describe, expect, it } from 'vitest';
import { at, beatTiles, cellOf, due, fader, hits, keepPattern, keys, maxTempo, minTempo, newBeat, nextTempo, press, readPattern, starterPattern, stepSeconds, trackColours, turnTempo } from './beat-game';

describe('beat machine', () => {
  it('maps the left four columns to the steps of the page shown', () => {
    const beat = newBeat();
    expect(cellOf(beat, 0)).toEqual({ track: 0, step: 0 });
    expect(cellOf(beat, 13)).toEqual({ track: 2, step: 3 });
    expect(cellOf({ ...beat, page: 1 }, 6)).toEqual({ track: 1, step: 5 });
    expect(cellOf(beat, keys.play)).toBeNull();
  });

  it('toggles a step on the page shown', () => {
    const beat = { ...newBeat(), page: 1 };
    const next = press(beat, 1);
    expect(next.pattern[0][5]).toBe(true);
    expect(press(next, 1).pattern[0][5]).toBe(false);
    expect(beat.pattern[0][5]).toBe(false);
  });

  it('plays and stops, switches pages and steps through tempos', () => {
    const playing = press(newBeat(), keys.play);
    expect(playing.playing).toBe(true);
    expect(press(at(playing, 3), keys.play)).toMatchObject({ playing: false, step: null });
    expect(press(press(newBeat(), keys.page), keys.page).page).toBe(0);
    expect(nextTempo(120)).toBe(140);
    expect(nextTempo(160)).toBe(80);
    expect(nextTempo(171)).toBe(80);
  });

  it('turns the tempo by 2 within its range', () => {
    expect(turnTempo(newBeat(), 'clockwise').tempo).toBe(122);
    expect(turnTempo(newBeat(), 'down').tempo).toBe(118);
    const fastest = { ...newBeat(), tempo: maxTempo };
    expect(turnTempo(fastest, 'up')).toBe(fastest);
  });

  it('takes faders as track volumes, the tempo and the overall volume', () => {
    expect(fader(newBeat(), 0, 50).volumes[0]).toBe(0.5);
    expect(fader(newBeat(), 2, 0).volumes[2]).toBe(0);
    expect(fader(newBeat(), 3, 0).tempo).toBe(minTempo);
    expect(fader(newBeat(), 3, 100).tempo).toBe(maxTempo);
    expect(fader(newBeat(), 4, 25).volumes[3]).toBe(0.25);
    const beat = newBeat();
    expect(fader(beat, 7, 50)).toBe(beat);
  });

  it('lists the steps due in the lookahead window, an eighth note apart', () => {
    expect(stepSeconds(120)).toBe(0.25);
    expect(due(1, 1.6, 0.25)).toEqual({ times: [1, 1.25, 1.5], next: 1.75, skipped: 0 });
    expect(due(2, 1.9, 0.25)).toEqual({ times: [], next: 2, skipped: 0 });
  });

  it('skips the steps missed while timers were slowed, instead of playing them all at once', () => {
    // Next was due at 1, but the clock is at 3: 8 steps of 0.25 s are gone; the beat resumes on the grid at 3.
    expect(due(1, 3.2, 0.25, 3)).toEqual({ times: [3], next: 3.25, skipped: 8 });
    // A step only just late still plays.
    expect(due(1, 1.2, 0.25, 1.03)).toEqual({ times: [1], next: 1.25, skipped: 0 });
  });

  it('knows which drums sound on a step', () => {
    expect(hits(newBeat(), 0)).toEqual(['kick', 'hat']);
    expect(hits(newBeat(), 2)).toEqual(['snare', 'hat']);
  });

  it('draws steps in their track colours, flashes the step that plays and changes nothing else', () => {
    const stopped = beatTiles(newBeat());
    expect(stopped[0]).toEqual({ tone: 'fill', colour: trackColours.kick });
    expect(stopped[1]).toEqual({ tone: 'empty' });
    expect(stopped[keys.play]).toMatchObject({ text: 'Play' });
    expect(stopped[keys.tempo]).toEqual({ tone: 'score', label: 'BPM', text: '120' });
    const playing = beatTiles(at(press(newBeat(), keys.play), 0));
    expect(playing[0]).toEqual({ tone: 'fill', colour: '#fafafc' });
    const changed = playing.filter((tile, key) => JSON.stringify(tile) !== JSON.stringify(stopped[key]));
    expect(changed).toHaveLength(3); // kick, hat and the Play key
  });

  it('keeps the pattern and falls back to the starter beat for anything else', () => {
    let stored: string | null = null;
    const storage = { getItem: () => stored, setItem: (_: string, value: string) => { stored = value; } };
    expect(readPattern(storage)).toEqual(starterPattern());
    const pattern = press(newBeat(), 1).pattern;
    keepPattern(storage, pattern);
    expect(readPattern(storage)).toEqual(pattern);
    stored = '[[true]]';
    expect(readPattern(storage)).toEqual(starterPattern());
  });
});
