// Starts the app itself, in portable mode, and uses it the way the interface
// would, over WebView2's remote debugging: its start, its window and its tray
// run nowhere else. Used by rust-coverage.mjs, which builds it with coverage
// and an identifier of its own, so the installed app's data is never touched.
// The sites are a server on this computer; nothing that would open a program,
// change what starts with the computer, read the clipboard or shut down is
// asked for. The window shows for a few seconds.
import { spawn } from 'node:child_process';
import { mkdirSync, rmSync } from 'node:fs';
import { createServer } from 'node:http';
import { dirname, join, resolve } from 'node:path';

/** The identifier the app is built with for this, and only for this. */
export const IDENTIFIER = 'io.github.voxdroid.pawchivecov';

const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

const listen = (server) =>
  new Promise((done) => server.listen(0, '127.0.0.1', () => done(server.address().port)));

/** A port nothing uses, for the debugger. */
export async function freePort() {
  for (;;) {
    const server = createServer();
    const port = await listen(server);
    await new Promise((done) => server.close(done));
    // (The development tools' own.)
    if (port !== 9555 && port !== 9556) return port;
  }
}

// Named as the sites name a file: by what is in it.
const FILE = `/aa/bb/${'a'.repeat(64)}.png`;

/** One creator with one post, whose file never arrives completely. */
function site() {
  const json = (response, body) => {
    response.writeHead(200, { 'content-type': 'application/json' });
    response.end(JSON.stringify(body));
  };
  return createServer((request, response) => {
    const { pathname } = new URL(request.url, 'http://localhost');
    if (pathname === '/api/v1/patreon/user/7/profile')
      return json(response, { id: '7', name: 'Aster', service: 'patreon' });
    if (pathname === '/api/v1/patreon/user/7/post/1')
      return json(response, {
        id: '1',
        user: '7',
        service: 'patreon',
        title: 'One',
        content: '',
        published: '2026-05-01T10:00:00',
        file: { name: 'a.png', path: FILE, server: 'https://n1.pawchive.pw' },
        attachments: [],
      });
    if (pathname === `/data${FILE}`) {
      response.writeHead(200, { 'content-length': 1_000_000 });
      response.write(Buffer.alloc(100_000));
      return;
    }
    response.writeHead(404);
    response.end();
  });
}

/** The page of the running app, as the debugger sees it. */
async function connect(port, app) {
  let page;
  let seen = 'nothing answers';
  // (The first start of the web view on a new computer takes a while.)
  for (let i = 0; i < 900 && !page && app.exitCode === null; i++) {
    await sleep(100);
    try {
      const list = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
      seen = JSON.stringify(list.map((t) => `${t.type} ${t.url}`));
      page = list.find((t) => t.type === 'page' && t.url.includes('tauri.localhost'));
    } catch {
      // Not listening yet.
    }
  }
  if (!page) throw new Error(`no page of the app (it ended with ${app.exitCode}; ${seen})`);
  const socket = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((done, failed) => {
    socket.onopen = done;
    socket.onerror = failed;
  });
  const waiting = new Map();
  let next = 0;
  socket.onmessage = (event) => {
    const message = JSON.parse(event.data);
    waiting.get(message.id)?.(message);
  };
  const evaluate = async (expression) => {
    const id = ++next;
    const reply = new Promise((done) => waiting.set(id, done));
    const params = { expression, awaitPromise: true, returnByValue: true };
    socket.send(JSON.stringify({ id, method: 'Runtime.evaluate', params }));
    const { result } = await reply;
    if (result.exceptionDetails)
      throw new Error(`${expression}: ${JSON.stringify(result.exceptionDetails)}`);
    return result.result.value;
  };
  const invoke = (command, args = {}) =>
    evaluate(
      `window.__TAURI_INTERNALS__.invoke(${JSON.stringify(command)}, ${JSON.stringify(args)})`,
    );
  for (let i = 0; !(await evaluate(`'__TAURI_INTERNALS__' in window`)); i++) {
    if (i > 100) throw new Error('the page has no bridge to the app');
    await sleep(100);
  }
  return { evaluate, invoke };
}

/** Waits until `check` answers with something true. */
async function until(what, check) {
  for (let i = 0; i < 300; i++) {
    const found = await check();
    if (found) return found;
    await sleep(100);
  }
  throw new Error(`the app: ${what} did not happen`);
}

function expect(what, holds) {
  if (!holds) throw new Error(`the app: ${what}`);
}

/**
 * `base` is what the app is started with; it says where the counts go. `port`
 * is the debugger's, which the app was built with.
 */
export async function driveApp(exe, base, port) {
  const data = resolve(dirname(exe), 'data');
  // What the web view and the window's saved place leave behind.
  const theirs = [process.env.APPDATA, process.env.LOCALAPPDATA].map((dir) =>
    join(dir, IDENTIFIER),
  );
  // The web view's helper programs let go of their files a while after the
  // app, longer on a busy computer.
  const clean = async () => {
    for (const dir of [data, ...theirs]) {
      for (let tries = 1; ; tries++) {
        try {
          rmSync(dir, { recursive: true, force: true });
          break;
        } catch (error) {
          if (tries === 120) throw error;
          await sleep(500);
        }
      }
    }
  };
  await clean();
  mkdirSync(data);

  const server = site();
  const origin = `http://127.0.0.1:${await listen(server)}`;
  const env = {
    ...base,
    PAWCHIVE_TEST_ORIGIN: origin,
  };
  let app;
  let exited;
  const start = () => {
    app = spawn(exe, [], { env, stdio: 'inherit' });
    exited = new Promise((done) => app.on('exit', done));
    return connect(port, app);
  };
  const quit = async (invoke) => {
    // (The answer may not arrive: the app is gone.)
    invoke('quit_app').catch(() => {});
    const code = await Promise.race([exited, sleep(30_000).then(() => 'still running')]);
    expect(`quits when asked (${code})`, code === 0);
  };
  try {
    const { evaluate, invoke } = await start();
    const info = await invoke('app_info');
    expect('runs in portable mode', info.portable && resolve(info.dataDir) === data);

    const window = (name) => invoke(`plugin:window|${name}`, { label: 'main' });
    const width = async () => (await window('inner_size')).width / (await window('scale_factor'));
    await until('the window showing by itself', () => window('is_visible'));
    expect('the first start is a small window', (await width()) < 760);

    await evaluate(`window.__links = []`);
    await evaluate(
      `window.__TAURI_INTERNALS__.invoke('plugin:event|listen', { event: 'open-links',
        target: { kind: 'Any' }, handler: window.__TAURI_INTERNALS__.transformCallback(
          (e) => window.__links.push(e.payload)) })`,
    );
    // The app's own two schemes, for the Library's files and the sites'
    // pictures, answer the page. (There is nothing under this name.)
    for (const scheme of ['pdl-media', 'pdl-site']) {
      const failed = await evaluate(`new Promise((done) => {
        const picture = new Image();
        picture.onerror = () => done(true);
        picture.onload = () => done(false);
        picture.src = 'http://${scheme}.localhost/nothing';
        setTimeout(() => done(false), 10000);
      })`);
      expect(`${scheme} says there is nothing there`, failed);
    }

    // Quiet, and nothing through this computer's proxy. A new language makes
    // the tray's menu again.
    const patch = {
      notifications: 'none',
      keepAwake: false,
      checkUpdates: false,
      proxy: { mode: 'none' },
      downloadDir: join(data, 'out'),
      language: 'de',
    };
    const saved = await invoke('update_settings', { patch });
    expect('the settings are saved', saved.downloadDir === patch.downloadDir);
    // (Until then every start makes the window small again.)
    await invoke('finish_setup');

    await invoke('fit_window', { small: false, animate: true });
    await until('the full window', async () => (await width()) > 760);
    await window('toggle_maximize');
    await until('the window maximized', () => window('is_maximized'));
    await invoke('fit_window', { small: false, animate: false });
    expect('a maximized window stays one', await window('is_maximized'));
    await invoke('fit_window', { small: true, animate: false });
    await until('the small window', async () => (await width()) < 760);
    await invoke('fit_window', { small: true, animate: false });
    expect('a window of the right size stays', (await width()) < 760);

    // Larger text takes a larger window along, and gives it back.
    const usual = await width();
    await invoke('update_settings', { patch: { textSize: 130 } });
    await until('the window growing with the text', async () => (await width()) > usual * 1.2);
    await invoke('update_settings', { patch: { textSize: 100 } });
    await until('the window as before', async () => (await width()) < usual * 1.1);

    // A download under way shows in the tray and on the task bar.
    await invoke('queue_links', {
      text: 'https://pawchive.pw/patreon/user/7/post/1',
      options: null,
    });
    await until('the download running', async () => {
      const jobs = await invoke('list_jobs');
      return jobs.some((job) => job.stats.active > 0 && job.stats.bytes > 0);
    });
    await sleep(2500);

    // A second start hands its link to this one and ends.
    const link = 'https://pawchive.pw/patreon/user/7';
    const second = spawn(exe, [link], { env, stdio: 'inherit' });
    await new Promise((done) => second.on('exit', done));
    await until('the link of a second start', () => evaluate(`window.__links.includes('${link}')`));

    await invoke('jobs_action_all', { action: 'pause' });

    // Larger text leaves a maximized window maximized (Windows would take it
    // out of that when the smallest size is set): it gets that size later.
    await window('toggle_maximize');
    await until('the window maximized', () => window('is_maximized'));
    await invoke('update_settings', { patch: { textSize: 150 } });
    await sleep(500);
    expect('larger text leaves a maximized window one', await window('is_maximized'));
    await window('toggle_maximize');
    await until('the window normal again', async () => !(await window('is_maximized')));
    await sleep(500);
    await window('toggle_maximize');
    await until('the window maximized', () => window('is_maximized'));
    // Closing keeps the app in the tray.
    await window('close');
    await until('the window hiding', async () => !(await window('is_visible')));

    await quit(invoke);

    // It opens as it was left: maximized, also with the larger text.
    const again = await start();
    const next = (name) => again.invoke(`plugin:window|${name}`, { label: 'main' });
    await until('the window showing again', () => next('is_visible'));
    await sleep(500);
    expect('a window left maximized opens maximized', await next('is_maximized'));
    await quit(again.invoke);
  } finally {
    // Only the process started here.
    if (app.exitCode === null) app.kill();
    await exited;
    server.closeAllConnections();
    server.close();
    await clean();
  }
}
