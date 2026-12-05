import { useEffect, useRef, useState } from 'react';
import { useT } from '../i18n-react';
import { DemoKeys } from './DemoKeys';
import { tilePng } from './key-tile';
import { flip, hide, keepMemoryBest, memoryTiles, mismatchMs, missed, movesKey, newMemory, readMemoryBest, won } from './memory-game';
import type { Memory } from './memory-game';
import type { DemoEnd, DemoRuntime } from './demo-runtime';

const storage = () => globalThis.localStorage ?? { getItem: () => null, setItem: () => {} };

// Memory match on the 15 keys, with the same cards shown here. A press on a key or a click on the board turns a card.
export function MemoryScreen({ runtime, pathHex, onEnd }: { runtime: DemoRuntime; pathHex: string; onEnd(end: DemoEnd | { reason: 'start-failed'; error: string }): void }) {
  const t = useT();
  const [memory, setMemory] = useState<Memory>(() => newMemory());
  const [ready, setReady] = useState(false);
  const [best, setBest] = useState(() => readMemoryBest(storage()));
  const [newBest, setNewBest] = useState(false);
  const current = useRef(memory);
  const ended = useRef(false);
  const hideTimer = useRef<ReturnType<typeof setTimeout> | null>(null);

  // Draws the game; resolves once the module shows it (or the drawing failed).
  const show = (next: Memory): Promise<void> => {
    current.current = next;
    setMemory(next);
    return runtime.render(memoryTiles(next)).catch(() => {});
  };

  const restart = () => {
    if (hideTimer.current) { clearTimeout(hideTimer.current); hideTimer.current = null; }
    setNewBest(false);
    void show(newMemory());
  };

  const onKey = (key: number) => {
    const before = current.current;
    if (key === movesKey) { if (won(before)) restart(); return; }
    const next = flip(before, key);
    if (next === before) return;
    const drawn = show(next);
    if (missed(next)) {
      // The miss turns back once both cards had their moment on the keys: the wait starts when the module shows them,
      // so a slow module still gives the player the whole time. A restart or leaving the demo moves past `next`.
      void drawn.then(() => {
        if (current.current !== next) return;
        hideTimer.current = setTimeout(() => { hideTimer.current = null; if (current.current === next) void show(hide(next)); }, mismatchMs);
      });
    } else if (won(next)) {
      const previous = readMemoryBest(storage());
      setBest(keepMemoryBest(storage(), next.moves));
      setNewBest(previous === 0 || next.moves < previous);
    }
  };

  useEffect(() => {
    let live = true;
    const finish = (end: Parameters<typeof onEnd>[0]) => { if (!ended.current) { ended.current = true; onEnd(end); } };
    runtime.start(pathHex, key => { if (live) onKey(key); }, end => finish(end)).then(
      () => { if (live) { setReady(true); void runtime.render(memoryTiles(current.current)).catch(() => {}); } },
      reason => { if (live) finish({ reason: 'start-failed', error: reason instanceof Error ? reason.message : String(reason) }); },
    );
    const onEsc = (event: KeyboardEvent) => { if (event.key === 'Escape') void runtime.end('user'); };
    window.addEventListener('keydown', onEsc);
    return () => {
      live = false;
      current.current = newMemory();  // a reveal still drawing starts no timer
      if (hideTimer.current) clearTimeout(hideTimer.current);
      window.removeEventListener('keydown', onEsc);
      void runtime.end('user');
    };
  // The demo starts once for this module; the handlers read the latest game through the ref.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [runtime, pathHex]);

  const headline = won(memory) ? t('demos.memory.won', { moves: memory.moves }) : t('demos.memory.playing');
  return <section className="panel demo-play" aria-label={t('demos.memory.name')}>
    <h2>{t('demos.memory.name')}</h2>
    {!ready && <p className="fine-print" role="status">{t('demos.starting')}</p>}
    <p role="status" className="demo-status">{headline}</p>
    <DemoKeys images={memoryTiles(memory).map(tile => tilePng(tile))} label={key => t('demos.key', { number: key + 1 })} onPress={ready ? onKey : undefined} />
    <p className="fine-print">{best > 0 ? t('demos.memory.best', { moves: memory.moves, best }) : t('demos.memory.moves', { moves: memory.moves })}{newBest && ` ${t('demos.whack.newBest')}`}</p>
    <div className="demo-actions">
      <button type="button" className="button" disabled={!ready} onClick={restart}>{t('demos.newGame')}</button>
      <button type="button" className="button" onClick={() => void runtime.end('user')}>{t('demos.exit')}</button>
    </div>
    <p className="fine-print">{t('demos.memory.hint')}</p>
  </section>;
}
