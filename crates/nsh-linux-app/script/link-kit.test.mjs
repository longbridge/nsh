// The Linux link kit of a small C program: it links again to one that runs,
// with glibc's stubs in place of the machine's glibc. Needs `cc` and `ld`.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import { test } from 'node:test'
import { fileURLToPath } from 'node:url'

const script = fileURLToPath(new URL('link-kit.js', import.meta.url))
const program = `#include <math.h>
#include <stdio.h>
extern char **environ;
int main(int n, char **v) {
  fprintf(stdout, "%.2f %d\\n", acosf(n / 2.0f), environ != 0);
  return 0;
}
`

test('a program links from its kit without the machine\'s glibc', { skip: process.platform !== 'linux' }, () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'nsh-link-kit-'))
  try {
    const at = name => path.join(dir, name)
    fs.writeFileSync(at('main.c'), program)
    execFileSync('cc', ['-O0', '-fPIE', '-c', at('main.c'), '-o', at('main.o')])
    const args = ['cc', at('main.o'), '-Wl,--as-needed', '-lm', '-lc', '-pie', '-o', at('whole')]
    fs.writeFileSync(at('args.txt'), args.map(a => `"${a}"`).join(' ') + '\n')
    execFileSync('node', [script, at('args.txt'), at('kit')])

    const rsp = fs.readFileSync(at('kit/link.rsp'), 'utf8')
    assert.doesNotMatch(rsp, /-l:(libc|libm|ld-linux)/)
    for (const name of ['libc.so.6', 'libm.so.6']) {
      assert.ok(rsp.includes('"${KIT}/lib/' + name + '"'), name)
      const real = execFileSync('cc', [`-print-file-name=${name}`], { encoding: 'utf8' }).trim()
      assert.ok(fs.statSync(at('kit/lib/' + name)).size < fs.statSync(real).size / 4, name)
    }

    fs.writeFileSync(at('link.rsp'), rsp.replaceAll('${KIT}', at('kit')))
    const libgcc = execFileSync('cc', ['-print-file-name=libgcc_s.so.1'], { encoding: 'utf8' }).trim()
    execFileSync('ld', [`-L${path.dirname(libgcc)}`, `@${at('link.rsp')}`, '-o', at('again')])
    execFileSync('cc', args.slice(1))
    const run = name => execFileSync(at(name), { encoding: 'utf8' })
    assert.equal(run('again'), '1.05 1\n')
    assert.equal(run('again'), run('whole'))
  } finally {
    fs.rmSync(dir, { recursive: true, force: true })
  }
})
