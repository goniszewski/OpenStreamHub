import type { Drawing } from './key-tile';
import { codeLength, numbers } from './safe-game';
import type { Safe } from './safe-game';

// The lock's face on the dial's round 240×240 screen: the number ring turned so the number the lock is on sits under
// the pointer at the top, that number large in the middle, and the numbers entered so far below it. Green once open,
// red while a wrong number shows.
export const dialSize = 240;

const centre = dialSize / 2;

export function drawSafeDial(ctx: Drawing, safe: Safe) {
  const accent = safe.open ? '#3ecf6b' : safe.wrong !== null ? '#ff5a4f' : '#f2c14e';
  ctx.fillStyle = '#000000';
  ctx.fillRect(0, 0, dialSize, dialSize);
  // The ring of ticks, every fifth one long and numbered; the lock's number at the top.
  ctx.strokeStyle = '#8a8f98';
  ctx.lineCap = 'round';
  ctx.fillStyle = '#c9ced6';
  ctx.font = 'bold 15px -apple-system, Helvetica, sans-serif';
  ctx.textAlign = 'center';
  ctx.textBaseline = 'middle';
  for (let mark = 0; mark < numbers; mark++) {
    const angle = ((mark - safe.value) / numbers) * Math.PI * 2 - Math.PI / 2;
    const long = mark % 5 === 0;
    const outer = 112;
    const inner = long ? 98 : 104;
    ctx.lineWidth = long ? 3 : 2;
    ctx.beginPath();
    ctx.moveTo(centre + Math.cos(angle) * inner, centre + Math.sin(angle) * inner);
    ctx.lineTo(centre + Math.cos(angle) * outer, centre + Math.sin(angle) * outer);
    ctx.stroke();
    if (long) ctx.fillText(String(mark), centre + Math.cos(angle) * 84, centre + Math.sin(angle) * 84);
  }
  // The pointer.
  ctx.fillStyle = accent;
  ctx.beginPath();
  ctx.moveTo(centre - 8, 2);
  ctx.lineTo(centre + 8, 2);
  ctx.lineTo(centre, 16);
  ctx.fill();
  // The number the lock is on, or OPEN.
  ctx.fillStyle = accent;
  ctx.font = safe.open ? 'bold 34px -apple-system, Helvetica, sans-serif' : 'bold 52px -apple-system, Helvetica, sans-serif';
  ctx.fillText(safe.open ? 'OPEN' : String(safe.wrong ?? safe.value), centre, centre - 6);
  // The combination so far: entered numbers, then a dot for each still to find.
  ctx.fillStyle = '#c9ced6';
  ctx.font = 'bold 16px -apple-system, Helvetica, sans-serif';
  const shown = Array.from({ length: codeLength }, (_, index) => index < safe.entered.length ? String(safe.entered[index]) : '•');
  ctx.fillText(shown.join('  '), centre, centre + 40);
}

// The lock's face as a base64 PNG, or null where it cannot be drawn.
export function safeDialPng(safe: Safe, create: () => HTMLCanvasElement | null = () => typeof document === 'undefined' ? null : document.createElement('canvas')): string | null {
  const canvas = create();
  if (!canvas) return null;
  canvas.width = dialSize;
  canvas.height = dialSize;
  const ctx = canvas.getContext('2d');
  if (!ctx) return null;
  drawSafeDial(ctx as unknown as Drawing, safe);
  const url = canvas.toDataURL('image/png');
  return url.startsWith('data:image/png;base64,') ? url.slice('data:image/png;base64,'.length) : null;
}
