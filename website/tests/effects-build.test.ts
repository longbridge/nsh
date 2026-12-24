import { afterEach, beforeEach, expect, test } from 'bun:test';
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { buildEffects } from '../scripts/effects.js';

let root: string;
const at = (...path: string[]) => join(root, ...path);

beforeEach(() => {
  root = mkdtempSync(join(tmpdir(), 'effects-build-'));
  for (const id of ['first', 'second', 'third']) {
    mkdirSync(at('effects', id), { recursive: true });
    writeFileSync(at('effects', id, 'App.tsx'), id);
  }
  mkdirSync(at('effects', 'no-source'));
  mkdirSync(at('demos'));
  mkdirSync(at('work'));
});
afterEach(() => rmSync(root, { recursive: true, force: true }));

/** A command line in place of `nsh`: `build --release -o <out> <source>`. */
function tool(script: string) {
  writeFileSync(at('nsh'), `#!/bin/sh\n${script}\n`, { mode: 0o755 });
  return at('nsh');
}
const build = (nsh: string) => buildEffects(nsh, at('effects'), at('demos'), at('work'));

test('each effect gets its own bundle, and one that does not build is left out', () => {
  const nsh = tool('if [ "$(cat "$5")" = second ]; then echo "no such name" >&2; exit 1; fi\nmkdir -p "$4" && cp "$5" "$4/bundle.js"');
  expect(build(nsh)).toEqual([{ id: 'second', why: 'no such name\n' }]);
  expect(readdirSync(at('demos')).sort()).toEqual(['fx-first.js', 'fx-third.js']);
  for (const id of ['first', 'third']) expect(readFileSync(at('demos', `fx-${id}.js`), 'utf8')).toBe(id);
});

test('a command line that does not run stops the build', () => {
  expect(() => build(at('gone'))).toThrow('does not run');
  expect(readdirSync(at('demos'))).toEqual([]);
});

test("a build that writes no bundle stops, and does not take another effect's", () => {
  expect(() => build(tool('if [ "$(cat "$5")" = first ]; then mkdir -p "$4" && cp "$5" "$4/bundle.js"; fi'))).toThrow();
  expect(readdirSync(at('demos'))).toEqual(['fx-first.js']);
});
