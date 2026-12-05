import { useEffect, useRef, useState } from 'react';
import { useT } from '../i18n-react';
import { DemoKeys } from './DemoKeys';
import { tilePng } from './key-tile';
import { safeDialPng } from './safe-dial';
import { enter, keepSafeBest, keys, newSafe, press, readSafeBest, reset, safeTiles, turn, turnStep, wrongMs } from './safe-game';
import type { Safe } from './safe-game';
import type { Tile } from './tictactoe-game';
import type { DemoEnd, DemoRuntime } from './demo-runtime';
import type { TurnModule } from './TwofoldScreen';

const storage = () => globalThis.localStorage ?? { getItem: () => null, setItem: () => {} };

const arrows: Record<string, number> = { ArrowLeft: -1, ArrowRight: 1, ArrowDown: -1, ArrowUp: 1 };

type TurnNotice = { key: 'demos.safe.turnsFailed'; error: string } | { key: 'demos.safe.turnsStopped' };

// Safe-cracker on the 15 keys. The lock turns from the keys, the Mac's arrow keys, and (when one is connected) a dial,
// knob or roller module, whose press enters the number. Only the newest picture is drawn, so a fast turn does not queue
// up key writes.
export function SafeScreen({ runtime, pathHex, turns, onEnd }: { runtime: DemoRuntime; pathHex: string; turns?: TurnModule; onEnd(end: DemoEnd | { reason: 'start-failed'; error: string }): void }) {
  const t = useT();
  const [safe, setSafe] = useState<Safe>(() => newSafe());
  const [ready, setReady] = useState(false);
  const [best, setBest] = useState(() => readSafeBest(storage()));
  const [seconds, setSeconds] = useState<number | null>(null);
  const [turnNotice, setTurnNotice] = useState<TurnNotice | null>(null);
  const [turnsJoined, setTurnsJoined] = useState(false);
  const current = useRef(safe);
  const startedAt = useRef<number | null>(null);
  const ended = useRef(false);
  const readyRef = useRef(false);
  const wrongTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const pending = useRef<Tile[] | null>(null);
  const drawing = useRef(false);
  // The dial module, once it joined as drawn, and its newest face waiting to be drawn (the dial takes a picture
  // about every 150 ms, so a fast turn skips faces rather than queueing them).
  const dial = useRef<DemoRuntime | null>(null);
  const dialPending = useRef<Safe | null>(null);
  const dialDrawing = useRef(false);

  const drawDial = (next: Safe) => {
    const on = dial.current;
    if (!on) return;
    dialPending.current = next;
    if (dialDrawing.current) return;
    dialDrawing.current = true;
    const loop = () => {
      const latest = dialPending.current;
      dialPending.current = null;
      if (!latest || dial.current !== on) { dialDrawing.current = false; return; }
      void on.renderDial(safeDialPng(latest)).catch(() => {}).then(loop);
    };
    loop();
  };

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

  const apply = (next: Safe) => {
    const before = current.current;
    if (next === before) return;
    current.current = next;
    setSafe(next);
    draw(safeTiles(next));
    drawDial(next);
    if (startedAt.current === null && !next.open) startedAt.current = performance.now();
    if (next.wrong !== null && before.wrong === null) {
      wrongTimer.current = setTimeout(() => { wrongTimer.current = null; if (current.current === next) apply(reset(next)); }, wrongMs);
    }
    if (next.open && !before.open && startedAt.current !== null) {
      const taken = Math.max(1, Math.round((performance.now() - startedAt.current) / 1000));
      setSeconds(taken);
      setBest(keepSafeBest(storage(), taken));
    }
  };

  const restart = () => {
    if (wrongTimer.current) { clearTimeout(wrongTimer.current); wrongTimer.current = null; }
    setSeconds(null);
    apply(newSafe());
    // The clock starts at the first turn or press of the new safe.
    startedAt.current = null;
  };

  const onKey = (key: number) => { if (key === keys.newSafe) restart(); else apply(press(current.current, key)); };
  const onTurn = (_control: number, gesture: string) => apply(turn(current.current, turnStep(gesture)));

  useEffect(() => {
    let live = true;
    const finish = (end: Parameters<typeof onEnd>[0]) => { if (!ended.current) { ended.current = true; onEnd(end); } };
    const second = turns ? runtime.another() : null;
    runtime.start(pathHex, key => { if (live) onKey(key); }, end => finish(end)).then(
      () => {
        if (!live) return;
        readyRef.current = true;
        setReady(true);
        draw(safeTiles(current.current));
        if (!second || !turns) return;
        // The dial takes input only in software mode, so it is started as drawn and shows the lock's face; knobs and
        // rollers have no software mode.
        second.start(turns.pathHex, () => { if (live) apply(enter(current.current)); }, end => {
          if (live && end.reason !== 'user') { setTurnsJoined(false); setTurnNotice({ key: 'demos.safe.turnsStopped' }); }
        }, (control, gesture) => { if (live) onTurn(control, gesture); }, turns.module === 'm131e').then(
          () => {
            if (!live) return;
            setTurnsJoined(true);
            // The dial joined in software mode: its screen shows the lock.
            if (turns.module === 'm131e') { dial.current = second; drawDial(current.current); }
          },
          reason => { if (live) setTurnNotice({ key: 'demos.safe.turnsFailed', error: reason instanceof Error ? reason.message : String(reason) }); },
        );
      },
      reason => { if (live) finish({ reason: 'start-failed', error: reason instanceof Error ? reason.message : String(reason) }); },
    );
    const onKeyboard = (event: KeyboardEvent) => {
      if (event.key === 'Escape') { void runtime.end('user'); return; }
      if (!live || !readyRef.current) return;
      if (event.key === 'Enter' || event.key === ' ') { event.preventDefault(); apply(enter(current.current)); return; }
      const by = arrows[event.key];
      if (by === undefined) return;
      event.preventDefault();
      apply(turn(current.current, event.shiftKey ? by * 5 : by));
    };
    window.addEventListener('keydown', onKeyboard);
    return () => {
      live = false;
      dial.current = null;
      if (wrongTimer.current) clearTimeout(wrongTimer.current);
      window.removeEventListener('keydown', onKeyboard);
      void second?.end('user');
      void runtime.end('user');
    };
  // The demo starts once for its modules; the handlers read the latest lock through the ref.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [runtime, pathHex, turns?.pathHex]);

  const headline = safe.open ? t('demos.safe.open', { seconds: seconds ?? 0, tries: safe.tries })
    : safe.wrong !== null ? t('demos.safe.wrong', { number: safe.wrong })
    : t('demos.safe.playing', { number: safe.entered.length + 1 });
  return <section className="panel demo-play" aria-label={t('demos.safe.name')}>
    <h2>{t('demos.safe.name')}</h2>
    {!ready && <p className="fine-print" role="status">{t('demos.starting')}</p>}
    <p role="status" className="demo-status">{headline}</p>
    <DemoKeys images={safeTiles(safe).map(tile => tilePng(tile))} label={key => t('demos.key', { number: key + 1 })} onPress={ready ? onKey : undefined} />
    <p className="fine-print">{best > 0 ? t('demos.safe.best', { seconds: best }) : t('demos.safe.noBest')}</p>
    {turns && turnsJoined && <p className="fine-print">{t('demos.safe.turnsJoined', { module: t(turns.name) })}</p>}
    {turns && turnNotice && <p className="fine-print" role="alert">{t(turnNotice.key, { module: t(turns.name), error: 'error' in turnNotice ? turnNotice.error : '' })}</p>}
    <div className="demo-actions">
      <button type="button" className="button" disabled={!ready} onClick={restart}>{t('demos.safe.newSafe')}</button>
      <button type="button" className="button" onClick={() => void runtime.end('user')}>{t('demos.exit')}</button>
    </div>
    <p className="fine-print">{t('demos.safe.hint')}</p>
  </section>;
}
