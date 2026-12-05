import { describe, expect, it } from 'vitest';
import type { Drawing } from './key-tile';
import { dialSize, drawSafeDial, safeDialPng } from './safe-dial';
import type { Safe } from './safe-game';

const safe = (change: Partial<Safe> = {}): Safe => ({ code: [5, 30, 12], entered: [], value: 7, tries: 0, wrong: null, open: false, ...change });

// Records what is drawn: each text with the fill colour it was drawn in.
function recorder() {
  const texts: { text: string; fill: string }[] = [];
  let ticks = 0;
  const ctx = {
    fillStyle: '', strokeStyle: '', lineWidth: 0, lineCap: '', font: '', textAlign: '', textBaseline: '',
    fillRect: () => {}, strokeRect: () => {}, beginPath: () => {}, moveTo: () => {}, lineTo: () => {}, arc: () => {},
    stroke: () => { ticks++; }, fill: () => {},
    fillText(text: string) { texts.push({ text, fill: this.fillStyle }); },
  };
  return { ctx: ctx as unknown as Drawing, texts, ticks: () => ticks };
}

describe('the safe on the dial', () => {
  it('shows the number the lock is on in the middle, the ring of numbers and the numbers found so far', () => {
    const { ctx, texts, ticks } = recorder();
    drawSafeDial(ctx, safe({ entered: [5] }));
    expect(ticks()).toBe(40);
    expect(texts.map(entry => entry.text)).toEqual(expect.arrayContaining(['0', '5', '35', '7', '5  •  •']));
  });

  it('turns red on a wrong number and green with OPEN once open', () => {
    const wrong = recorder();
    drawSafeDial(wrong.ctx, safe({ wrong: 9 }));
    expect(wrong.texts.find(entry => entry.text === '9')?.fill).toBe('#ff5a4f');
    const open = recorder();
    drawSafeDial(open.ctx, safe({ open: true, entered: [5, 30, 12] }));
    expect(open.texts.find(entry => entry.text === 'OPEN')?.fill).toBe('#3ecf6b');
    expect(open.texts.map(entry => entry.text)).toContain('5  30  12');
  });

  it('draws at the dial screen size, or not at all without a canvas', () => {
    let size = 0;
    const canvas = {
      width: 0, height: 0,
      getContext: () => recorder().ctx,
      toDataURL() { size = this.width; return 'data:image/png;base64,QUJD'; },
    };
    expect(safeDialPng(safe(), () => canvas as unknown as HTMLCanvasElement)).toBe('QUJD');
    expect(size).toBe(dialSize);
    expect(safeDialPng(safe(), () => null)).toBeNull();
  });
});
