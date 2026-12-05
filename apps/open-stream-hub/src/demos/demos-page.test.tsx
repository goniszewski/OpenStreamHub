import { describe, expect, it } from 'vitest';
import { renderToStaticMarkup } from 'react-dom/server';
import { DemosPage } from '../DemosPage';
import type { DemoRuntime } from './demo-runtime';

const render = (desktop: boolean, modules: string[]) => renderToStaticMarkup(<DemosPage desktop={desktop} devices={modules.map(module => ({ module }))} />);

import { DemoKeys } from './DemoKeys';
import { SpeedTestScreen } from './SpeedTestScreen';
import { TwofoldScreen } from './TwofoldScreen';
import { WhackScreen } from './WhackScreen';
import { MemoryScreen } from './MemoryScreen';
import { SafeScreen } from './SafeScreen';
import { BeatScreen } from './BeatScreen';
import { SimonScreen } from './SimonScreen';

describe('DemoKeys', () => {
  it('shows the 15-key module with each key\'s picture and a name for every key', () => {
    const markup = renderToStaticMarkup(<DemoKeys images={Array.from({ length: 15 }, (_, key) => key === 2 ? 'QUJD' : null)} label={key => `Key ${key + 1}`} onPress={() => {}} />);
    expect(markup).toContain('15x Key IPS Display');
    expect(markup.match(/image-control key-display demo-key/g)).toHaveLength(15);
    expect(markup).toContain('aria-label="Key 15"');
    expect(markup).toContain('src="data:image/png;base64,QUJD"');
    expect(markup.match(/<img src="data:image/g)).toHaveLength(1);
  });
});

describe('SpeedTestScreen', () => {
  it('waits for the Start button before it takes the module, and offers Exit', () => {
    const runtime = { getPhase: () => 'idle' } as unknown as DemoRuntime;
    const markup = renderToStaticMarkup(<SpeedTestScreen runtime={runtime} pathHex="ab" onEnd={() => {}} />);
    expect(markup).toContain('Display speed test');
    expect(markup).toContain('Ready. The test takes about a minute.');
    expect(markup).toContain('>Start the test<');
    expect(markup).toContain('>Exit<');
    expect(markup).not.toContain('<pre');
  });
});

describe('WhackScreen', () => {
  it('offers both modes and waits for Start before anything moves', () => {
    const runtime = { getPhase: () => 'idle' } as unknown as DemoRuntime;
    const markup = renderToStaticMarkup(<WhackScreen runtime={runtime} pathHex="ab" onEnd={() => {}} />);
    expect(markup).toContain('>Reaction test<');
    expect(markup).toContain('A 30-second round');
    expect(markup).toContain('Score 0 · best 0');
    expect(markup).toContain('>Exit<');
    expect(markup.match(/image-control key-display demo-key/g)).toHaveLength(15);
  });
});

describe('TwofoldScreen', () => {
  it('shows the board, the score and how to play, and offers New game and Exit', () => {
    const runtime = { getPhase: () => 'idle', start: () => new Promise(() => {}), end: async () => {}, another: () => runtime } as unknown as DemoRuntime;
    const markup = renderToStaticMarkup(<TwofoldScreen runtime={runtime} pathHex="ab" onEnd={() => {}} />);
    expect(markup).toContain('Twofold');
    expect(markup).toContain('Press an edge key');
    expect(markup).toMatch(/Score 0 · best \d+ · 0 moves/);
    expect(markup).toContain('>New game<');
    expect(markup).toContain('>Exit<');
    expect(markup).toContain('arrow keys');
    expect(markup.match(/image-control key-display demo-key/g)).toHaveLength(15);
  });
});

describe('MemoryScreen', () => {
  it('shows the cards face down, the moves and how to play', () => {
    const runtime = { getPhase: () => 'idle', start: () => new Promise(() => {}), end: async () => {} } as unknown as DemoRuntime;
    const markup = renderToStaticMarkup(<MemoryScreen runtime={runtime} pathHex="ab" onEnd={() => {}} />);
    expect(markup).toContain('Memory match');
    expect(markup).toContain('Press a key to turn a card');
    expect(markup).toMatch(/Moves 0/);
    expect(markup).toContain('>New game<');
    expect(markup).toContain('>Exit<');
    expect(markup.match(/image-control key-display demo-key/g)).toHaveLength(15);
  });
});

describe('SimonScreen', () => {
  it('shows the four pads dim, the round and best, and waits for Start', () => {
    const runtime = { getPhase: () => 'idle', start: () => new Promise(() => {}), end: async () => {} } as unknown as DemoRuntime;
    const markup = renderToStaticMarkup(<SimonScreen runtime={runtime} pathHex="ab" onEnd={() => {}} />);
    expect(markup).toContain('Simon says');
    expect(markup).toContain('Press Start on the last key');
    expect(markup).toContain('>New game<');
    expect(markup).toContain('>Exit<');
    expect(markup.match(/image-control key-display demo-key/g)).toHaveLength(15);
  });
});

describe('SafeScreen', () => {
  it('asks for the first number and offers a new safe', () => {
    const runtime = { getPhase: () => 'idle', start: () => new Promise(() => {}), end: async () => {}, another: () => runtime } as unknown as DemoRuntime;
    const markup = renderToStaticMarkup(<SafeScreen runtime={runtime} pathHex="ab" onEnd={() => {}} />);
    expect(markup).toContain('Safe-cracker');
    expect(markup).toContain('Find number 1 of 3');
    expect(markup).toContain('>New safe<');
    expect(markup).toContain('arrow keys');
    expect(markup.match(/image-control key-display demo-key/g)).toHaveLength(15);
  });
});

describe('BeatScreen', () => {
  it('starts stopped at 120 BPM and offers Play, the starter beat and Exit', () => {
    const runtime = { getPhase: () => 'idle', start: () => new Promise(() => {}), end: async () => {}, another: () => runtime } as unknown as DemoRuntime;
    const markup = renderToStaticMarkup(<BeatScreen runtime={runtime} pathHex="ab" onEnd={() => {}} />);
    expect(markup).toContain('Beat machine');
    expect(markup).toContain('Rows are kick, snare and hi-hat');
    expect(markup).toContain('>Play<');
    expect(markup).toContain('>Starter beat<');
    expect(markup).toContain('>Exit<');
    expect(markup.match(/image-control key-display demo-key/g)).toHaveLength(15);
  });
});

describe('DemosPage', () => {
  it('lists the new demos and words what their extra module does', () => {
    const runtime = {} as DemoRuntime;
    const alone = renderToStaticMarkup(<DemosPage desktop devices={[{ module: 'm4315', path_hex: 'ab' }]} runtime={runtime} />);
    expect(alone).toContain('Memory match');
    expect(alone).toContain('Simon says');
    expect(alone).toContain('A Dial module or 3-knob module or Roller module, when connected, turns the lock.');
    expect(alone).toContain('faders mix the drums');
    const faders = renderToStaticMarkup(<DemosPage desktop devices={[{ module: 'm4315', path_hex: 'ab' }, { module: 'm005s', path_hex: 'ef' }, { module: 'm131e', path_hex: 'cd' }]} runtime={runtime} />);
    expect(faders).toContain('The 5-fader module joins in while it plays.');
    expect(faders).toContain('The Dial module turns the lock too');
  });
  it('lists Twofold on the keys and names the module whose turns also move', () => {
    const runtime = {} as DemoRuntime;
    const alone = renderToStaticMarkup(<DemosPage desktop devices={[{ module: 'm4315', path_hex: 'ab' }]} runtime={runtime} />);
    expect(alone).toContain('Twofold');
    expect(alone).toContain('A Roller module or 3-knob module, when connected, makes moves too.');
    const knobs = renderToStaticMarkup(<DemosPage desktop devices={[{ module: 'm4315', path_hex: 'ab' }, { module: 'm003k', path_hex: 'cd' }]} runtime={runtime} />);
    expect(knobs).toContain('The 3-knob module makes moves too while it plays.');
  });
  it('lists tic-tac-toe, says what it needs and that profile actions pause, and disables Play with no module', () => {
    const markup = render(true, ['m131e']);
    expect(markup).toContain('Tic-tac-toe');
    expect(markup).toContain('Display speed test');
    expect(markup).toContain('Needs 15-key module: not connected: 15-key module.');
    expect(markup).toContain('class="demo-tag">15-key module');
    expect(markup).toContain('Your profile’s actions are paused while a demo runs.');
    expect(markup).toMatch(/<button[^>]*disabled=""[^>]*>Play<\/button>/);
  });
  it('enables Play once a 15-key module is connected in the desktop app', () => {
    const runtime = {} as DemoRuntime;
    const markup = renderToStaticMarkup(<DemosPage desktop devices={[{ module: 'm4315', path_hex: 'ab' }]} runtime={runtime} />);
    expect(markup).toContain('Needs 15-key module.');
    expect(markup).toContain('class="demo-tag present">15-key module');
    expect(markup).not.toContain('not connected: ');
    expect(markup).not.toMatch(/<button[^>]*disabled/);
  });
  it('is read-only in the browser preview even with a module listed', () => {
    const markup = render(false, ['m4315']);
    expect(markup).toContain('cannot play them');
    expect(markup).toMatch(/<button[^>]*disabled=""[^>]*>Play<\/button>/);
  });
});
