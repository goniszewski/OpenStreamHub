import { useEffect, useRef, useState } from 'react';
import { useT } from '../i18n-react';
import { DemoKeys } from './DemoKeys';
import { tilePng } from './key-tile';
import { begin, gapMs, keepSimonBest, keys, litMs, newSimon, nextRound, nextRoundMs, padOf, pads, pressMs, pressPad, readSimonBest, round, roundDone, score, shown, simonTiles } from './simon-game';
import type { Simon } from './simon-game';
import { createTones, silentTones } from './simon-audio';
import type { Tones } from './simon-audio';
import type { DemoEnd, DemoRuntime } from './demo-runtime';

const storage = () => globalThis.localStorage ?? { getItem: () => null, setItem: () => {} };
const soundCheckMs = 300;  // how long a resume may take before the Turn on sound button shows
const leadInMs = 500;      // the pause before the game shows a sequence

// Simon says on the 15 keys: four pads, each a column of three keys, light up with a note in a sequence one longer each
// round, and the player presses them back. Each pad is lit only once the module shows it, so a slow module still shows
// every pad for its whole time.
export function SimonScreen({ runtime, pathHex, onEnd }: { runtime: DemoRuntime; pathHex: string; onEnd(end: DemoEnd | { reason: 'start-failed'; error: string }): void }) {
  const t = useT();
  const [simon, setSimon] = useState<Simon>(newSimon);
  const [lit, setLit] = useState<number | null>(null);
  const [ready, setReady] = useState(false);
  const [best, setBest] = useState(() => readSimonBest(storage()));
  const [soundBlocked, setSoundBlocked] = useState(false);
  const current = useRef(simon);
  const litNow = useRef<number | null>(null);
  const bestNow = useRef(best);
  const flash = useRef(0);
  const timers = useRef(new Set<ReturnType<typeof setTimeout>>());
  const tones = useRef<Tones | null>(null);
  const ended = useRef(false);

  const sound = () => tones.current ??= createTones() ?? silentTones();
  const after = (ms: number) => new Promise<void>(resolve => {
    const timer = setTimeout(() => { timers.current.delete(timer); resolve(); }, ms);
    timers.current.add(timer);
  });
  const cancelTimers = () => { timers.current.forEach(timer => clearTimeout(timer)); timers.current.clear(); };

  // Draws the game with `pad` lit; resolves once the module shows it (or the drawing failed).
  const draw = (next: Simon, pad: number | null): Promise<void> => {
    current.current = next;
    litNow.current = pad;
    setSimon(next);
    setLit(pad);
    return runtime.render(simonTiles(next, pad, bestNow.current)).catch(() => {});
  };

  // Asks for sound. A held-back resume() may never settle until a click, so the button is offered after a short wait.
  const askForSound = () => {
    const kit = sound();
    const settle = () => { if (tones.current === kit) setSoundBlocked(!kit.running); };
    void kit.resume().catch(() => {}).then(settle);
    setTimeout(settle, soundCheckMs);
  };

  // Lights the sequence of `game`, pad by pad, then hands the turn to the player. Stops when the game moves on.
  const showSequence = async (game: Simon) => {
    await after(leadInMs);
    for (const pad of game.sequence) {
      if (current.current !== game) return;
      await draw(game, pad);
      if (current.current !== game) return;
      sound().play(pads[pad].frequency, litMs(round(game)));
      await after(litMs(round(game)));
      if (current.current !== game) return;
      await draw(game, null);
      await after(gapMs(round(game)));
    }
    if (current.current === game) void draw(shown(game), null);
  };

  const startGame = () => {
    cancelTimers();
    flash.current++;
    askForSound();
    const game = begin();
    void draw(game, null);
    void showSequence(game);
  };

  const onKey = (key: number) => {
    const before = current.current;
    if (key === keys.start) { if (before.phase === 'ready' || before.phase === 'over') startGame(); return; }
    const pad = padOf(key);
    if (pad === null) return;
    const next = pressPad(before, pad);
    if (next === before) return;
    const token = ++flash.current;
    if (next.phase === 'over') {
      sound().buzz();
      const reached = score(next);
      if (reached > bestNow.current) { bestNow.current = keepSimonBest(storage(), reached); setBest(bestNow.current); }
      void draw(next, null);
      return;
    }
    sound().play(pads[pad].frequency, pressMs);
    void draw(next, pad).then(() => after(pressMs)).then(() => {
      // Only the press that lit it turns it off: a later press, or a round that has moved on, owns the keys now.
      if (flash.current === token && current.current === next && litNow.current === pad) void draw(next, null);
    });
    if (roundDone(next)) {
      const reached = score(next);
      if (reached > bestNow.current) { bestNow.current = keepSimonBest(storage(), reached); setBest(bestNow.current); }
      void after(nextRoundMs).then(() => {
        if (current.current !== next) return;
        flash.current++;
        const following = nextRound(next);
        void draw(following, null);
        void showSequence(following);
      });
    }
  };

  useEffect(() => {
    let live = true;
    const finish = (end: Parameters<typeof onEnd>[0]) => { if (!ended.current) { ended.current = true; onEnd(end); } };
    runtime.start(pathHex, key => { if (live) onKey(key); }, end => finish(end)).then(
      () => { if (live) { setReady(true); void runtime.render(simonTiles(current.current, null, bestNow.current)).catch(() => {}); } },
      reason => { if (live) finish({ reason: 'start-failed', error: reason instanceof Error ? reason.message : String(reason) }); },
    );
    const onEsc = (event: KeyboardEvent) => { if (event.key === 'Escape') void runtime.end('user'); };
    window.addEventListener('keydown', onEsc);
    return () => {
      live = false;
      current.current = newSimon();  // a sequence still showing stops
      cancelTimers();
      tones.current?.close();
      tones.current = null;
      window.removeEventListener('keydown', onEsc);
      void runtime.end('user');
    };
  // The demo starts once for this module; the handlers read the latest game through the ref.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [runtime, pathHex]);

  const headline = simon.phase === 'ready' ? t('demos.simon.ready')
    : simon.phase === 'showing' ? t('demos.simon.watch', { round: round(simon) })
      : simon.phase === 'over' ? t('demos.simon.over', { count: score(simon) })
        : roundDone(simon) ? t('demos.simon.roundDone') : t('demos.simon.yourTurn', { left: simon.sequence.length - simon.step });
  return <section className="panel demo-play" aria-label={t('demos.simon.name')}>
    <h2>{t('demos.simon.name')}</h2>
    {!ready && <p className="fine-print" role="status">{t('demos.starting')}</p>}
    <p role="status" className="demo-status">{headline}</p>
    <DemoKeys images={simonTiles(simon, lit, best).map(tile => tilePng(tile))} label={key => t('demos.key', { number: key + 1 })} onPress={ready ? onKey : undefined} />
    {soundBlocked && <p className="fine-print" role="alert">{t('demos.beat.soundBlocked')}{' '}
      <button type="button" className="button compact" onClick={askForSound}>{t('demos.beat.soundOn')}</button></p>}
    <div className="demo-actions">
      <button type="button" className="button" disabled={!ready} onClick={startGame}>{t('demos.newGame')}</button>
      <button type="button" className="button" onClick={() => void runtime.end('user')}>{t('demos.exit')}</button>
    </div>
    <p className="fine-print">{t('demos.simon.hint')}</p>
  </section>;
}
