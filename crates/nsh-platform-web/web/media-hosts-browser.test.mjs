// Which hosts a published app's images, videos and sounds come from, end to end: the fixture app `tests/web/media-hosts`
// packaged for the web, whose `nsh.json` lists `listed.test` and `cdn.test` under `network.hosts`. A redirect from one
// to the other loads; one to `other.test` asks nothing of it. The app's own files, `data:` and `blob:` images show.
//
// Run: nsh package tests/web/media-hosts --target web -o <dir>, then
//   NSH_MEDIA_HOSTS_SITE=<dir>/<the site> node --test crates/nsh-platform-web/web/media-hosts-browser.test.mjs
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
const site = process.env.NSH_MEDIA_HOSTS_SITE;

const types = { '.html': 'text/html', '.js': 'text/javascript', '.mjs': 'text/javascript', '.wasm': 'application/wasm',
  '.json': 'application/json', '.css': 'text/css', '.png': 'image/png' };

const image = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNgaGj4DwAEBQKA0fJ0xwAAAABJRU5ErkJggg==', 'base64');
const clip = readFileSync(new URL('../tests/video/clip.mp4', import.meta.url));

/** Serves `root` as 127.0.0.1, and the hosts' media, on a free port; `seen` gets the requests of the hosts. */
async function serve(root, seen) {
  const server = createServer((req, res) => {
    const { hostname, pathname } = new URL(req.url, `http://${req.headers.host}`);
    if (hostname.endsWith('.test')) {
      if (pathname !== '/favicon.ico') seen.push(hostname + pathname);
      const [, way, name] = pathname.split('/');
      const headers = { 'access-control-allow-origin': '*' };
      if (way === 'to-cdn') res.writeHead(302, { ...headers, location: `http://cdn.test/${name}` }).end();
      else if (way === 'to-other') res.writeHead(302, { ...headers, location: `http://other.test/${name}` }).end();
      else if (/\.mp4$/.test(pathname)) res.writeHead(200, { ...headers, 'content-type': 'video/mp4' }).end(clip);
      else res.writeHead(200, { ...headers, 'content-type': 'image/png' }).end(image);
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

test('the images, videos and sounds of a published app come from the hosts nsh.json lists',
  // CI names its Chrome (`CHROME`): the test then runs, or fails without it.
  { skip: !process.env.CHROME && (!chromium || !site) && 'needs NSH_MEDIA_HOSTS_SITE (a packaged tests/web/media-hosts) and a Chromium' }, async () => {
    const seen = [];
    const server = await serve(site, seen);
    const profile = mkdtempSync(join(tmpdir(), 'nsh-media-hosts-'));
    const port = server.address().port;
    const proc = spawn(chromium, ['--headless', '--no-sandbox', '--disable-dev-shm-usage', '--window-size=800,700',
      '--no-first-run', '--no-proxy-server', `--host-resolver-rules=MAP *.test:80 127.0.0.1:${port}`, '--user-data-dir=' + profile,
      '--remote-debugging-port=0', `http://127.0.0.1:${port}/`], { stdio: 'ignore' });
    const exited = new Promise((r) => { proc.once('exit', r); proc.once('error', r); });
    try {
      const shown = ['asset', 'data', 'blob', 'direct', 'redirected', 'video-to-cdn', 'sound-to-cdn']
        .map((what) => `listed.test/loaded/${what}`).concat('cdn.test/poster.png');
      const until = async (done, what) => {
        for (const end = Date.now() + 60000; !done(); await new Promise((r) => setTimeout(r, 100))) {
          if (Date.now() > end) throw Error(`timed out waiting for ${what}; the hosts were asked for:\n${seen.join('\n')}`);
        }
      };
      await until(() => shown.every((what) => seen.includes(what)), 'what the app may show');
      for (const name of ['image.png', 'video.mp4', 'poster.png', 'sound.mp4']) {
        await until(() => seen.includes(`listed.test/to-other/${name}`), name);
      }
      // Time for the redirects above to be followed, were they let through.
      await new Promise((r) => setTimeout(r, 1500));
      assert.deepEqual(seen.filter((path) => path.startsWith('other.test/')), [], 'an unlisted host was asked for media');
    } finally {
      proc.kill();
      await exited;
      server.close();
      // Not `rmSync`: in Node 22 its retries leave what Chromium's last processes wrote since, and all fail.
      await rm(profile, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
    }
  });
