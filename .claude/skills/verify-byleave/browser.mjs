// A headless Microsoft Edge driven over the DevTools protocol, with nothing
// to install: Node 22+ has WebSocket built in, and Edge ships with Windows.
//
// As a library:
//   import { open } from './browser.mjs';
//   const b = await open({ width: 360, height: 780, mobile: true });
//   await b.goto(link);                       // the dashboard's link
//   await b.waitFor("document.body.innerText.includes('Phones')");
//   await b.click('Phones');                  // a button by its words
//   await b.fill('input[name=name]', 'pixel');
//   await b.shot('.verification/62/phones.png');
//   console.log(await b.eval('document.title'));
//   await b.close();
//
// As a command:
//   node browser.mjs shot <url> <out.png> [--width N] [--height N] [--mobile]
//   node browser.mjs text <url> [--width N]
//
// `desk.mesh` and `desk` resolve to 127.0.0.2 in this browser, the mesh's
// stand-in address launch.ps1 uses for the network dashboard.
import { spawn } from 'node:child_process';
import { mkdtempSync, readFileSync, existsSync, writeFileSync, rmSync, mkdirSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, dirname } from 'node:path';
import { pathToFileURL } from 'node:url';

const EDGE = [
  'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe',
  'C:/Program Files/Microsoft/Edge/Application/msedge.exe',
].find(existsSync);

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

class Cdp {
  constructor(url) {
    this.ws = new WebSocket(url);
    this.id = 0;
    this.pending = new Map();
    this.waiters = [];
    this.ws.onmessage = (m) => {
      const msg = JSON.parse(m.data);
      if (msg.id && this.pending.has(msg.id)) {
        const { resolve, reject } = this.pending.get(msg.id);
        this.pending.delete(msg.id);
        msg.error ? reject(new Error(`${msg.error.message}`)) : resolve(msg.result);
      } else if (msg.method) {
        this.waiters = this.waiters.filter((w) => !(w.method === msg.method && (w.resolve(msg.params), true)));
      }
    };
  }
  ready() {
    return new Promise((resolve, reject) => { this.ws.onopen = resolve; this.ws.onerror = reject; });
  }
  send(method, params = {}) {
    const id = ++this.id;
    this.ws.send(JSON.stringify({ id, method, params }));
    return new Promise((resolve, reject) => this.pending.set(id, { resolve, reject }));
  }
  next(method, ms = 15000) {
    return new Promise((resolve, reject) => {
      const w = { method, resolve };
      this.waiters.push(w);
      setTimeout(() => { this.waiters = this.waiters.filter((x) => x !== w); reject(new Error(`no ${method} in ${ms} ms`)); }, ms);
    });
  }
}

export async function open({ width = 1280, height = 900, mobile = false } = {}) {
  if (!EDGE) throw new Error('Microsoft Edge was not found');
  const profile = mkdtempSync(join(tmpdir(), 'verify-byleave-'));
  const proc = spawn(EDGE, [
    '--headless=new', '--remote-debugging-port=0', `--user-data-dir=${profile}`,
    '--no-first-run', '--no-default-browser-check', '--disable-extensions', '--disable-sync',
    '--host-resolver-rules=MAP desk.mesh 127.0.0.2, MAP desk 127.0.0.2',
    'about:blank',
  ], { stdio: 'ignore' });
  const portFile = join(profile, 'DevToolsActivePort');
  for (let i = 0; !existsSync(portFile) || !readFileSync(portFile, 'utf8').includes('\n'); i++) {
    if (i > 200) throw new Error('Edge did not open its debugging port');
    await sleep(100);
  }
  const [port, browserPath] = readFileSync(portFile, 'utf8').trim().split('\n');
  const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
  const page = targets.find((t) => t.type === 'page');
  const cdp = new Cdp(page.webSocketDebuggerUrl);
  await cdp.ready();
  await cdp.send('Page.enable');
  await cdp.send('Runtime.enable');
  await cdp.send('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: mobile ? 2 : 1, mobile });
  if (mobile) await cdp.send('Emulation.setTouchEmulationEnabled', { enabled: true });

  const api = {
    cdp,
    /** Load a URL and wait for its load event. */
    async goto(url) {
      const loaded = cdp.next('Page.loadEventFired');
      await cdp.send('Page.navigate', { url });
      await loaded;
      await sleep(300);
    },
    /** The value of a page expression (promises awaited). */
    async eval(expression) {
      const r = await cdp.send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
      if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description || r.exceptionDetails.text);
      return r.result.value;
    },
    /** Wait until a page expression is true. */
    async waitFor(expression, ms = 15000) {
      const deadline = Date.now() + ms;
      for (;;) {
        try { if (await api.eval(expression)) return; } catch { /* the page is loading */ }
        if (Date.now() > deadline) throw new Error(`waited ${ms} ms for: ${expression}`);
        await sleep(150);
      }
    },
    /** Click the button whose words are `words` (exactly, trimmed). */
    async click(words, selector = 'button') {
      const done = await api.eval(`(() => {
        const b = [...document.querySelectorAll(${JSON.stringify(selector)})]
          .find((e) => e.textContent.trim() === ${JSON.stringify(words)} && e.offsetParent !== null);
        if (!b) return false;
        b.click();
        return true;
      })()`);
      if (!done) throw new Error(`no visible ${selector} "${words}"`);
      await sleep(200);
    },
    /** Type into a field, as a user does. */
    async fill(selector, value) {
      const done = await api.eval(`(() => {
        const e = document.querySelector(${JSON.stringify(selector)});
        if (!e) return false;
        e.focus(); e.value = ${JSON.stringify(value)};
        e.dispatchEvent(new Event('input', { bubbles: true }));
        return true;
      })()`);
      if (!done) throw new Error(`no field ${selector}`);
    },
    /** Submit the form a field belongs to, as pressing its button does. */
    async submit(selector) {
      await api.eval(`document.querySelector(${JSON.stringify(selector)}).form.requestSubmit()`);
      await sleep(200);
    },
    /** The page's visible text. */
    text() { return api.eval('document.body.innerText'); },
    /** Whether the page is wider than the screen. */
    overflows() { return api.eval('document.documentElement.scrollWidth > window.innerWidth'); },
    /** A PNG of the page; `full` for the whole page rather than the screen. */
    async shot(path, { full = false } = {}) {
      let clip;
      if (full) {
        const m = await cdp.send('Page.getLayoutMetrics');
        clip = { x: 0, y: 0, width: Math.ceil(m.cssContentSize.width), height: Math.ceil(m.cssContentSize.height), scale: 1 };
      }
      const r = await cdp.send('Page.captureScreenshot', { format: 'png', captureBeyondViewport: full, ...(clip ? { clip } : {}) });
      mkdirSync(dirname(path), { recursive: true });
      writeFileSync(path, Buffer.from(r.data, 'base64'));
      return path;
    },
    async close() {
      try {
        const b = new Cdp(`ws://127.0.0.1:${port}${browserPath}`);
        await b.ready();
        b.send('Browser.close').catch(() => {});
      } catch { /* already gone */ }
      for (let i = 0; i < 50 && proc.exitCode === null; i++) await sleep(100);
      if (proc.exitCode === null) proc.kill();
      await sleep(300);
      try { rmSync(profile, { recursive: true, force: true }); } catch { /* Edge still holds a file */ }
    },
  };
  return api;
}

// -- the command ------------------------------------------------------------
const HELP = `usage:
  node browser.mjs shot <url> <out.png> [--width N] [--height N] [--mobile] [--full]
  node browser.mjs text <url> [--width N] [--mobile]
Prints JSON: { "ok": true, ... } or { "ok": false, "error": "..." }.`;

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [cmd, url, out] = process.argv.slice(2);
  const flag = (n, d) => { const i = process.argv.indexOf(n); return i > 0 ? Number(process.argv[i + 1]) : d; };
  const has = (n) => process.argv.includes(n);
  if (!cmd || cmd === '--help' || !url) { console.log(HELP); process.exit(cmd ? 0 : 1); }
  const b = await open({ width: flag('--width', 1280), height: flag('--height', 900), mobile: has('--mobile') });
  try {
    await b.goto(url);
    await sleep(1000);
    if (cmd === 'shot') console.log(JSON.stringify({ ok: true, file: await b.shot(out, { full: has('--full') }), overflows: await b.overflows() }));
    else if (cmd === 'text') console.log(JSON.stringify({ ok: true, text: await b.text() }));
    else console.log(HELP);
  } catch (e) {
    console.log(JSON.stringify({ ok: false, error: e.message }));
    process.exitCode = 1;
  } finally {
    await b.close();
  }
}
