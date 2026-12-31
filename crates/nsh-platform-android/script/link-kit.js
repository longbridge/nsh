// Makes the link kit of Android's release library for one ABI (#1644): the
// objects and static libraries its link reads, rustc's metadata taken out of
// each rlib, the NDK's start files, builtins and stubs of the system's
// libraries, and `link.rsp`, the `ld.lld` arguments with `${KIT}` for the
// kit's directory, so that `nsh package` links the library again with
// `rust-lld -flavor gnu` alone, on a machine with no NDK
// (crates/nsh-cli/src/runner_link.rs).
//
//   cargo rustc --release -p nsh-platform-android --lib --crate-type cdylib \
//     --target <triple> --features link-gates \
//     -- -C save-temps --print link-args=linkargs.txt
//   node link-kit.js linkargs.txt <ndk's llvm-ar> <kit-dir>
//
// The NDK's clang prints the linker command it would run (`-###`).
const fs = require('fs'), path = require('path'), { spawnSync } = require('child_process');
const tieTables = require('../../nsh-linux-app/script/link-order.js');
const [cmdFile, ar, kit] = process.argv.slice(2);

// Shell words: rustc prints `NAME="value" ... "cc" "arg" ...`.
const words = line => {
  const out = [];
  let cur = null, quoted = false;
  for (let i = 0; i < line.length; i++) {
    const c = line[i];
    if (quoted) {
      if (c === '\\' && i + 1 < line.length) cur += line[++i];
      else if (c === '"') quoted = false;
      else cur += c;
    } else if (c === '"') { quoted = true; cur = cur ?? ''; }
    else if (/\s/.test(c)) { if (cur !== null) out.push(cur); cur = null; }
    else cur = (cur ?? '') + c;
  }
  if (cur !== null) out.push(cur);
  return out;
};

const line = fs.readFileSync(cmdFile, 'utf8').split('\n').find(l => l.trim());
const cc = words(line);
while (cc.length && /^[A-Z_]+=/.test(cc[0])) cc.shift();
const [compiler, ...ccArgs] = cc;
fs.rmSync(kit, { recursive: true, force: true });
const lib = path.join(kit, 'lib');
fs.mkdirSync(lib, { recursive: true });
// On Windows the NDK's per-target compilers are batch files.
const shell = compiler.endsWith('.cmd');
const clang = () => spawnSync(compiler, ['-###', ...ccArgs], { encoding: 'utf8', maxBuffer: 1 << 28, shell });
let hash = clang();
// rustc prints the arguments of its first try, and tries again without one
// this clang does not know (`-mfix-cortex-a53-843419` before clang 19).
for (let unknown; (unknown = /unknown argument:? '([^']+)'/.exec(hash.stderr || '')); hash = clang()) {
  const at = ccArgs.indexOf(unknown[1]);
  if (at < 0) break;
  ccArgs.splice(at, 1);
}
const ldLine = (hash.stderr || '').split('\n').find(l => /ld(\.lld)?(\.exe)?"? /.test(l) && l.includes('-shared'));
if (!ldLine) { console.error(hash.error || hash.stderr); process.exit(1); }
const args = words(ldLine).slice(1);

const names = new Set();
let size = 0, tied = 0;
const take = src => {
  let name = path.basename(src).replace(/\.rlib$/, '.a');
  for (let n = 1; names.has(name); n++) name = name.replace(/^(.*?)(-\d+)?(\.[^.]+)$/, `$1-${n}$3`);
  names.add(name);
  const out = path.join(lib, name);
  fs.copyFileSync(src, out);
  if (src.endsWith('.rlib')) {
    const list = spawnSync(ar, ['t', out], { encoding: 'utf8' });
    if (list.status) { console.error(src, list.stderr); process.exit(1); }
    if (list.stdout.split(/\r?\n/).includes('lib.rmeta')) {
      const r = spawnSync(ar, ['d', out, 'lib.rmeta'], { encoding: 'utf8' });
      if (r.status) { console.error(src, r.stderr); process.exit(1); }
    }
  }
  if (name.endsWith('.rcgu.o')) tied += tieTables(out);
  size += fs.statSync(out).size;
  return '${KIT}/lib/' + name;
};
// rustc's list of the symbols to export. It names every `#[no_mangle]`
// function, the gates' parts (`src/gates.rs`) among them, and the linker
// keeps what is exported: without those names it can drop a part.
const versionScript = file => {
  const text = fs.readFileSync(file, 'utf8')
    .replace(/^\s*"?nsh_(have|part|std|feature)_\w+"?;\s*\n/gm, '');
  fs.writeFileSync(path.join(lib, 'exports.map'), text);
  return '${KIT}/lib/exports.map';
};

const dirs = args.filter(a => a.startsWith('-L')).map(a => a.slice(2));
const out = [];
let dynamic = true;
for (let i = 0; i < args.length; i++) {
  const a = args[i];
  if (a === '-o' || a === '-plugin') { i++; continue; }
  if (a.startsWith('-plugin-opt') || a.startsWith('--sysroot') || a.startsWith('-L')) continue;
  if (a.startsWith('--version-script=')) { out.push('--version-script=' + versionScript(a.slice(17))); continue; }
  if (a === '-Bstatic' || a === '-Bdynamic') dynamic = a === '-Bdynamic';
  if (a.startsWith('-l')) {
    const name = a.slice(2);
    const want = name.startsWith(':') ? [name.slice(1)]
      : dynamic ? [`lib${name}.so`, `lib${name}.a`] : [`lib${name}.a`];
    const found = dirs.flatMap(d => want.map(w => path.join(d, w))).find(f => fs.existsSync(f));
    if (!found) { console.error('not found:', a); process.exit(1); }
    out.push(take(found));
    continue;
  }
  if (!a.startsWith('-') && /\.(o|a|so|rlib)$/.test(a)) {
    if (!fs.existsSync(a)) { console.error('not found:', a); process.exit(1); }
    out.push(take(a));
    continue;
  }
  out.push(a);
}
// The library shipped is stripped; so is the one linked again.
out.push('--strip-all');
fs.writeFileSync(path.join(kit, 'link.rsp'), out.map(a => `"${a.replace(/"/g, '\\"')}"`).join('\n') + '\n');
console.log(`${names.size} files, ${(size / 1048576).toFixed(1)} MB in ${kit}, ${tied} exception tables tied to their functions`);
