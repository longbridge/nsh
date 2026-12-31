// Which hosts a web view of a published app may show, end to end: the fixture app `tests/web/web-view-hosts` packaged
// for the web, whose `nsh.json` lists `listed.test` under `webview.hosts`. A redirect, a script and a link that lead a
// web view to `other.test` load nothing from there; a frame nested in a listed page does.
//
// Run: nsh package tests/web/web-view-hosts --target web -o <dir>, then
//   NSH_WEB_VIEW_HOSTS_SITE=<dir>/<the site> node --test crates/nsh-platform-web/web/web-view-hosts-browser.test.mjs
// Skipped without a site or a Chromium, unless `CHROME` names one.
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, statSync } from 'node:fs';
import { rm } from 'node:fs/promises';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { extname, join, normalize } from 'node:path';
import test from 'node:test';

const chromium = [process.env.CHROME, 'chromium', 'chromium-browser', 'google-chrome',
  '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'].filter(Boolean).find((name) => {
  try { execFileSync(name, ['--version'], { stdio: 'ignore' }); return true; } catch { return false; }
});
const site = process.env.NSH_WEB_VIEW_HOSTS_SITE;

const types = { '.html': 'text/html', '.js': 'text/javascript', '.mjs': 'text/javascript', '.wasm': 'application/wasm',
  '.json': 'application/json', '.css': 'text/css' };

/** What the pages of `listed.test` do; every other page of either host is a plain one. */
const pages = {
  '/location': '<script>location.href = "http://other.test/from-location"</script>',
  '/link': '<a href="http://other.test/from-link">Other site</a><script>document.querySelector("a").click()</script>',
  '/nested': '<iframe src="http://other.test/nested-in-listed"></iframe>',
  '/blob': `<script>location.href = URL.createObjectURL(new Blob(
    ['<img src="http://listed.test/shown-by-blob">'], { type: 'text/html' }))</script>`,
};

/** Serves `root` as 127.0.0.1, and the two hosts' pages, on a free port; `seen` gets the requests of the hosts. */
async function serve(root, seen) {
  const server = createServer((req, res) => {
    const { hostname, pathname } = new URL(req.url, `http://${req.headers.host}`);
    if (hostname.endsWith('.test')) {
      if (pathname !== '/favicon.ico') seen.push(hostname + pathname);
      if (pathname === '/redirect') res.writeHead(302, { location: 'http://other.test/from-redirect' });
      else res.writeHead(200, { 'content-type': 'text/html' });
      res.end(pages[pathname] ?? '<p>A page</p>');
      return;
    }
    let file = join(root, normalize(decodeURIComponent(pathname)).replace(/^(\.\.[/\\])+/, ''));
    if (existsSync(file) && statSync(file).isDirectory()) file = join(file, 'index.html');
    if (!existsSync(file)) { res.writeHead(404); res.end(); return; }
    res.writeHead(200, { 'content-type': types[extname(file)] ?? 'application/octet-stream' });
    res.end(readFileSync(file));
  });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  return server;
}

test('a web view of a published app stays on the hosts nsh.json lists',
  // CI names its Chrome (`CHROME`): the test then runs, or fails without it.
  { skip: !process.env.CHROME && (!chromium || !site) && 'needs NSH_WEB_VIEW_HOSTS_SITE (a packaged tests/web/web-view-hosts) and a Chromium' }, async () => {
    const seen = [];
    const server = await serve(site, seen);
    const profile = mkdtempSync(join(tmpdir(), 'nsh-web-view-hosts-'));
    const port = server.address().port;
    const proc = spawn(chromium, ['--headless', '--no-sandbox', '--disable-dev-shm-usage', '--window-size=800,700',
      '--no-first-run', '--no-proxy-server', `--host-resolver-rules=MAP *.test:80 127.0.0.1:${port}`, '--user-data-dir=' + profile,
      '--remote-debugging-port=0', `http://127.0.0.1:${port}/`], { stdio: 'ignore' });
    const exited = new Promise((r) => { proc.once('exit', r); proc.once('error', r); });
    try {
      const shown = ['listed.test/page', 'listed.test/redirect', 'listed.test/location', 'listed.test/link',
        'listed.test/nested', 'other.test/nested-in-listed', 'listed.test/blob', 'listed.test/shown-by-blob',
        'listed.test/shown-by-html', 'listed.test/framed-by-html'];
      const until = async (done, what) => {
        for (const end = Date.now() + 60000; !done(); await new Promise((r) => setTimeout(r, 100))) {
          if (Date.now() > end) throw Error(`timed out waiting for ${what}; the hosts were asked for:\n${seen.join('\n')}`);
        }
      };
      await until(() => shown.every((page) => seen.includes(page)), 'the pages web views may show');
      // Time for the moves the pages above made, were they let through.
      await new Promise((r) => setTimeout(r, 1500));
      assert.deepEqual(seen.filter((page) => !shown.includes(page)), [], 'a web view asked for a page of an unlisted host');
    } finally {
      proc.kill();
      await exited;
      server.close();
      // Not `rmSync`: in Node 22 its retries leave what Chromium's last processes wrote since, and all fail.
      await rm(profile, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
    }
  });
