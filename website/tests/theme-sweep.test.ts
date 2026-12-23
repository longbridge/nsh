import { expect, test } from 'bun:test';
import { sweepAt, sweepTheme } from '../src/lib/theme-sweep';

test('the page leans in, lets go, and the light leaves it', () => {
  expect(sweepAt(0)).toMatchObject({ gather: 0, ring: 0, light: 0, over: false });
  expect(sweepAt(619).gather).toBeGreaterThan(0.98);
  // The light waits above the page until the theme changes under the picture.
  expect(sweepAt(619).front).toBeLessThan(0);
  expect(sweepAt(620).ripple).toBeGreaterThan(0);
  expect(sweepAt(900).gather).toBe(0);
  let front = -1;
  for (let now = 0; !sweepAt(now).over; now += 16) {
    expect(sweepAt(now).front).toBeGreaterThanOrEqual(front);
    front = sweepAt(now).front;
  }
  // Past the page's foot, its trailing ends (0.12) and soft edge (0.12) too.
  expect(front).toBeGreaterThan(1.24);
});

test('a hidden page just changes', () => {
  const before = globalThis.document;
  globalThis.document = { hidden: true } as Document;
  try {
    let changes = 0;
    sweepTheme(() => changes++, {} as Element, true);
    expect(changes).toBe(1);
  } finally {
    globalThis.document = before;
  }
});
