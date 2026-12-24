// Bundles the effects of the catalog for one version of the site
// (`versions.js`), with that version's own command line.
import { spawnSync } from 'node:child_process';
import { cpSync, existsSync, readdirSync } from 'node:fs';
import { join } from 'node:path';

/**
 * Builds each effect of `dir` with `nsh` into `demos` as `fx-<id>.js` and
 * returns the ones left out, those that do not build. A command line that does
 * not run is no fault of an effect: that stops the build, which would else
 * publish the version without any.
 *
 * @param {string} nsh
 * @param {string} dir
 * @param {string} demos
 * @param {string} work A folder for what is built, a new one for each effect: none can get another's bundle.
 * @returns {{ id: string, why: string }[]}
 */
export function buildEffects(nsh, dir, demos, work) {
  const left = [];
  for (const id of readdirSync(dir)) {
    const source = join(dir, id, 'App.tsx');
    if (!existsSync(source)) continue;
    const out = join(work, `fx-${id}`);
    const built = spawnSync(nsh, ['build', '--release', '-o', out, source], { encoding: 'utf8' });
    if (built.error) throw new Error(`the effects cannot be built, ${nsh} does not run: ${built.error.message}`);
    if (built.status === 0) cpSync(join(out, 'bundle.js'), join(demos, `fx-${id}.js`));
    else left.push({ id, why: built.stderr || built.stdout || `stopped by ${built.signal}` });
  }
  return left;
}
