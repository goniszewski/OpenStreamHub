import { useEffect, useRef, useState } from 'react';
import { useT } from '../i18n-react';
import { DemoKeys } from './DemoKeys';
import { tilePng } from './key-tile';
import { at, beatTiles, due, fader, hits, keepPattern, keys, newBeat, press, readPattern, stepCount, stepSeconds, tracks, turnTempo } from './beat-game';
import type { Beat } from './beat-game';
import { createDrumKit } from './beat-audio';
import type { DrumKit } from './beat-audio';
import type { Tile } from './tictactoe-game';
import type { DemoEnd, DemoRuntime } from './demo-runtime';
import type { TurnModule } from './TwofoldScreen';

const storage = () => globalThis.localStorage ?? { getItem: () => null, setItem: () => {} };
// The scheduler looks this far ahead on the audio clock, every `tickMs`.
const lookaheadSeconds = 0.12;
const tickMs = 25;
const soundCheckMs = 300;  // how long a resume may take before the Turn on sound button shows

// Keeps time without sound, where Web Audio is missing.
const silentKit = (): DrumKit => ({ get now() { return performance.now() / 1000; }, running: true, resume: async () => {}, play: () => {}, close: () => {} });

type TurnNotice = { key: 'demos.beat.turnsFailed'; error: string } | { key: 'demos.beat.turnsStopped' };

// The beat machine on the 15 keys, with the same grid shown here. Sound comes from the Mac; the keys show the pattern
// and flash each step that plays. Only the newest picture is drawn, so a slow module skips flashes, never beats.
export function BeatScreen({ runtime, pathHex, turns, onEnd }: { runtime: DemoRuntime; pathHex: string; turns?: TurnModule; onEnd(end: DemoEnd | { reason: 'start-failed'; error: string }): void }) {
  const t = useT();
  const [beat, setBeat] = useState<Beat>(() => newBeat(readPattern(storage())));
  const [ready, setReady] = useState(false);
  const [soundBlocked, setSoundBlocked] = useState(false);
  const [turnNotice, setTurnNotice] = useState<TurnNotice | null>(null);
  const [turnsJoined, setTurnsJoined] = useState(false);
  const current = useRef(beat);
  const ended = useRef(false);
  const kit = useRef<DrumKit | null>(null);
  const clock = useRef<{ interval: ReturnType<typeof setInterval>; next: number; step: number } | null>(null);
  const flashes = useRef(new Set<ReturnType<typeof setTimeout>>());
  const pending = useRef<Tile[] | null>(null);
  const drawing = useRef(false);

  const draw = (next: Tile[]) => {
    pending.current = next;
    if (drawing.current) return;
    drawing.current = true;
    const loop = () => {
      const latest = pending.current;
      pending.current = null;
      if (!latest) { drawing.current = false; return; }
      void runtime.render(latest).catch(() => {}).then(loop);
    };
    loop();
  };

  const apply = (next: Beat) => {
    const before = current.current;
    if (next === before) return;
    current.current = next;
    setBeat(next);
    if (next.pattern !== before.pattern) keepPattern(storage(), next.pattern);
    draw(beatTiles(next));
  };

  const drums = () => kit.current ??= createDrumKit() ?? silentKit();

  const tick = () => {
    const running = clock.current;
    const drumKit = kit.current;
    if (!running || !drumKit) return;
    const beatNow = current.current;
    const { times, next, skipped } = due(running.next, drumKit.now + lookaheadSeconds, stepSeconds(beatNow.tempo), drumKit.now);
    running.step = (running.step + skipped) % stepCount;
    for (const time of times) {
      const step = running.step;
      running.step = (step + 1) % stepCount;
      for (const track of hits(beatNow, step)) drumKit.play(track, time, beatNow.volumes[tracks.indexOf(track)] * beatNow.volumes[3]);
      // The key flashes when the step sounds, not when it is queued.
      const handle = setTimeout(() => {
        flashes.current.delete(handle);
        if (clock.current === running) apply(at(current.current, step));
      }, Math.max(0, (time - drumKit.now) * 1000));
      flashes.current.add(handle);
    }
    running.next = next;
  };

  const stopClock = () => {
    if (clock.current) clearInterval(clock.current.interval);
    clock.current = null;
    flashes.current.forEach(clearTimeout);
    flashes.current.clear();
  };

  const startClock = () => {
    stopClock();
    const drumKit = drums();
    // A press on the module is not a click in the app, so the browser may keep the sound off until one.
    askForSound(drumKit);
    clock.current = { interval: setInterval(tick, tickMs), next: drumKit.now + 0.05, step: 0 };
    tick();
  };

  // Asks for sound. A held-back resume() may never settle until a click, so the button is offered after a short wait
  // whatever the promise does, and taken away once the kit runs.
  const askForSound = (drumKit: DrumKit) => {
    const settle = () => { if (kit.current === drumKit) setSoundBlocked(!drumKit.running); };
    void drumKit.resume().catch(() => {}).then(settle);
    setTimeout(settle, soundCheckMs);
  };

  // A click here is one the browser counts, so the kit may start now; the beat keeps playing.
  const turnOnSound = () => askForSound(drums());

  const onKey = (key: number) => {
    const next = press(current.current, key);
    if (key === keys.play) { if (next.playing) startClock(); else stopClock(); }
    apply(next);
  };

  useEffect(() => {
    let live = true;
    const finish = (end: Parameters<typeof onEnd>[0]) => { if (!ended.current) { ended.current = true; onEnd(end); } };
    const second = turns ? runtime.another() : null;
    runtime.start(pathHex, key => { if (live) onKey(key); }, end => finish(end)).then(
      () => {
        if (!live) return;
        setReady(true);
        draw(beatTiles(current.current));
        if (!second || !turns) return;
        // Faders set the volumes and the tempo; a knob, roller or dial turns the tempo, and its press plays or stops.
        second.start(turns.pathHex, () => { if (live) onKey(keys.play); }, end => {
          if (live && end.reason !== 'user') { setTurnsJoined(false); setTurnNotice({ key: 'demos.beat.turnsStopped' }); }
        }, (_control, gesture) => { if (live) apply(turnTempo(current.current, gesture)); }, turns.module === 'm131e',
        (control, percent) => { if (live) apply(fader(current.current, control, percent)); }).then(
          () => { if (live) setTurnsJoined(true); },
          reason => { if (live) setTurnNotice({ key: 'demos.beat.turnsFailed', error: reason instanceof Error ? reason.message : String(reason) }); },
        );
      },
      reason => { if (live) finish({ reason: 'start-failed', error: reason instanceof Error ? reason.message : String(reason) }); },
    );
    const onKeyboard = (event: KeyboardEvent) => {
      if (event.key === 'Escape') { void runtime.end('user'); return; }
      if (event.key === ' ' && live) { event.preventDefault(); onKey(keys.play); }
    };
    window.addEventListener('keydown', onKeyboard);
    return () => {
      live = false;
      stopClock();
      kit.current?.close();
      kit.current = null;
      window.removeEventListener('keydown', onKeyboard);
      void second?.end('user');
      void runtime.end('user');
    };
  // The demo starts once for its modules; the handlers read the latest beat through the ref.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [runtime, pathHex, turns?.pathHex]);

  const turnsText = turns?.module === 'm005s' ? 'demos.beat.turnsFaders' : 'demos.beat.turnsTempo';
  return <section className="panel demo-play" aria-label={t('demos.beat.name')}>
    <h2>{t('demos.beat.name')}</h2>
    {!ready && <p className="fine-print" role="status">{t('demos.starting')}</p>}
    <p role="status" className="demo-status">{t(beat.playing ? 'demos.beat.playing' : 'demos.beat.stopped', { tempo: beat.tempo })}</p>
    <DemoKeys images={beatTiles(beat).map(tile => tilePng(tile))} label={key => t('demos.key', { number: key + 1 })} onPress={ready ? onKey : undefined} />
    {soundBlocked && <p className="fine-print" role="alert">{t('demos.beat.soundBlocked')}{' '}
      <button type="button" className="button compact" onClick={turnOnSound}>{t('demos.beat.soundOn')}</button></p>}
    {turns && turnsJoined && <p className="fine-print">{t(turnsText, { module: t(turns.name) })}</p>}
    {turns && turnNotice && <p className="fine-print" role="alert">{t(turnNotice.key, { module: t(turns.name), error: 'error' in turnNotice ? turnNotice.error : '' })}</p>}
    <div className="demo-actions">
      <button type="button" className="button" disabled={!ready} onClick={() => onKey(keys.play)}>{t(beat.playing ? 'demos.beat.stop' : 'demos.beat.play')}</button>
      <button type="button" className="button" disabled={!ready} onClick={() => apply({ ...current.current, pattern: newBeat().pattern })}>{t('demos.beat.reset')}</button>
      <button type="button" className="button" onClick={() => void runtime.end('user')}>{t('demos.exit')}</button>
    </div>
    <p className="fine-print">{t('demos.beat.hint')}</p>
  </section>;
}
