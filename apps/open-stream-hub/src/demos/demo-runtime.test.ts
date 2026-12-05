import { describe, expect, it } from 'vitest';
import { DemoRuntime } from './demo-runtime';

function setup(options: { failStart?: boolean; neverReady?: boolean } = {}) {
  const handlers: Record<string, (event: { payload: unknown }) => void> = {};
  const calls: { command: string; args: Record<string, unknown> | undefined }[] = [];
  const keys: number[] = [];
  const ends: unknown[] = [];
  const timeouts: (() => void)[] = [];
  const runtime = new DemoRuntime({
    invoke: (async (command: string, args?: Record<string, unknown>) => {
      calls.push({ command, args });
      if (command === 'demo_start') {
        if (options.failStart) throw new Error('the module is busy');
        if (!options.neverReady) queueMicrotask(() => handlers['demo://record']({ payload: { service_id: `service:${String(args?.pathHex).toLowerCase()}`, record: { type: 'service_start' } } }));
      }
      return undefined;
    }) as never,
    listen: async (event, handler) => { handlers[event] = handler; return () => { delete handlers[event]; }; },
    render: tile => typeof tile === 'string' ? tile : null,
    setTimeout: callback => { timeouts.push(callback); return timeouts.length; },
    clearTimeout: () => {},
  });
  const commands = () => calls.map(call => call.command);
  const press = (control: number, gesture = 'pressed', id = 'service:ab') => handlers['demo://record']?.({ payload: { service_id: id, record: { type: 'event', event: { control, gesture } } } });
  return { runtime, handlers, calls, commands, keys, ends, timeouts, press, begin: () => runtime.start('AB', key => keys.push(key), end => ends.push(end)) };
}

describe('DemoRuntime', () => {
  it('holds the module, passes key presses on and reads its own events', async () => {
    const { runtime, commands, keys, press, begin } = setup();
    await begin();
    expect(runtime.getPhase()).toBe('running');
    expect(commands()).toEqual(['demo_start']);
    press(4); press(5, 'released'); press(6, 'pressed', 'service:other');
    expect(keys).toEqual([4]);
  });

  it('passes turns on beside presses, and drops other gestures', async () => {
    const { runtime, press } = setup();
    const keys: number[] = [];
    const turned: string[] = [];
    await runtime.start('AB', key => keys.push(key), () => {}, (control, turn) => turned.push(`${control}:${turn}`));
    press(0, 'clockwise'); press(1, 'up'); press(0, 'left'); press(2, 'position_changed'); press(1, 'pressed'); press(0, 'down', 'service:other');
    expect(turned).toEqual(['0:clockwise', '1:up', '0:left']);
    expect(keys).toEqual([1]);
  });

  it('passes fader positions on as 0 to 100, and drops ones it cannot read', async () => {
    const { runtime, handlers } = setup();
    const positions: [number, number][] = [];
    await runtime.start('AB', () => {}, () => {}, undefined, false, (control, percent) => positions.push([control, percent]));
    const fader = (control: number, value: unknown) => handlers['demo://record']({ payload: { service_id: 'service:ab', record: { type: 'event', event: { control, gesture: 'position_changed', value } } } });
    fader(2, { type: 'position', raw: 512, maximum: 1023 });
    fader(0, { type: 'position', raw: 2000, maximum: 1000 });
    fader(1, { type: 'position', raw: 5, maximum: 0 });
    fader(1, undefined);
    expect(positions).toEqual([[2, 50], [0, 100]]);
  });

  it('makes another runtime for a second module, with its own run', async () => {
    const { runtime, commands, calls } = setup();
    const second = runtime.another();
    expect(second).not.toBe(runtime);
    expect(runtime.another()).toBe(second);
    expect(second.getPhase()).toBe('idle');
    await runtime.start('AB', () => {}, () => {});
    expect(runtime.getPhase()).toBe('running');
    expect(commands()).toEqual(['demo_start']);
    expect(calls[0].args).toEqual({ pathHex: 'AB' });
    await second.start('CD', () => {}, () => {}, () => {}, false);
    expect(calls[1]).toEqual({ command: 'demo_start', args: { pathHex: 'CD', drawn: false } });
  });

  it('draws only the tiles that changed since they were last drawn', async () => {
    const { runtime, calls, begin } = setup();
    await begin();
    await runtime.render(['a', 'b', 'c']);
    await runtime.render(['a', 'B', 'c']);
    const drawn = calls.filter(call => call.command === 'demo_key_image').map(call => `${call.args!.key}:${call.args!.imageBase64}`);
    expect(drawn).toEqual(['0:a', '1:b', '2:c', '1:B']);
    expect(calls.at(-1)!.args).toMatchObject({ serviceId: 'service:ab' });
  });

  it('draws a picture on the dial only when it changed, and only while running', async () => {
    const { runtime, calls, begin } = setup();
    await runtime.renderDial('face');
    await begin();
    await runtime.renderDial('face');
    await runtime.renderDial('face');
    await runtime.renderDial(null);
    await runtime.renderDial('next');
    const drawn = calls.filter(call => call.command === 'demo_dial_image').map(call => call.args!.imageBase64);
    expect(drawn).toEqual(['face', 'next']);
    expect(calls.at(-1)!.args).toEqual({ serviceId: 'service:ab', imageBase64: 'next' });
  });

  it('hands the module back when it ends, and tells the demo why', async () => {
    const { runtime, commands, ends, handlers, begin } = setup();
    await begin();
    await runtime.end();
    expect(commands()).toEqual(['demo_start', 'demo_end']);
    expect(ends).toEqual([{ reason: 'user' }]);
    expect(runtime.getPhase()).toBe('idle');
    expect(handlers['demo://record']).toBeUndefined();
    await runtime.end();
    expect(commands()).toHaveLength(2);
  });

  it('ends itself when the module goes away', async () => {
    const { runtime, commands, ends, handlers, begin } = setup();
    await begin();
    handlers['demo://status']({ payload: { service_id: 'service:ab', state: 'exited' } });
    await new Promise(resolve => setTimeout(resolve, 0));
    expect(commands()).toEqual(['demo_start', 'demo_end']);
    expect(ends).toEqual([{ reason: 'module-stopped', error: 'The module stopped answering.' }]);
    expect(runtime.getPhase()).toBe('idle');
  });

  it('gives the module back when the start is refused or it never gets ready', async () => {
    const refused = setup({ failStart: true });
    await expect(refused.begin()).rejects.toThrow('busy');
    expect(refused.commands()).toEqual(['demo_start', 'demo_end']);
    expect(refused.runtime.getPhase()).toBe('idle');
    expect(refused.ends).toEqual([]);

    const slow = setup({ neverReady: true });
    const starting = slow.begin();
    await new Promise(resolve => setTimeout(resolve, 0));
    slow.timeouts[0]();
    await expect(starting).rejects.toThrow('did not get ready');
    expect(slow.commands()).toEqual(['demo_start', 'demo_end']);
  });

  it('lets a start made while the module is still being handed back wait for it', async () => {
    const { runtime, commands, begin } = setup();
    await begin();
    const ending = runtime.end();
    const again = begin();
    await ending;
    await again;
    expect(runtime.getPhase()).toBe('running');
    expect(commands()).toEqual(['demo_start', 'demo_end', 'demo_start']);
  });

  it('survives a page that mounts, cleans up and mounts again at once', async () => {
    const { runtime, commands, ends, begin } = setup();
    const first = begin();
    const cancelled = runtime.end();
    await expect(first).rejects.toThrow('cancelled');
    await cancelled;
    await begin();
    expect(runtime.getPhase()).toBe('running');
    // The cancelled start never touched the module.
    expect(commands()).toEqual(['demo_start']);
    expect(ends).toEqual([]);
  });
});
