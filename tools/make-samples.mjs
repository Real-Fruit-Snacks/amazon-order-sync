#!/usr/bin/env node
// Run the real server on made-up orders and keep exactly what it writes.
//
// tools/samples.json holds three orders shaped like the extension's POST /api/sync body. This
// starts the server (the built program: target/release or target/debug, or AOS_SERVER_BIN)
// against a temporary notes folder, with no Gemini key and no network
// (product images come from a throwaway image server on 127.0.0.1), posts the orders, and copies
// the notes it wrote to docs/samples/. Then it writes the project page's slips and notes between
// the <!-- samples:begin --> and <!-- samples:end --> markers in docs/index.html, so the page
// shows the same text. tools/make-slip.py draws the usage guide illustration from the same files.
//
//   node tools/make-samples.mjs
//
// CI runs it and fails if docs/samples/ or docs/index.html changed.
import { spawn } from 'node:child_process';
import fsSync from 'node:fs';
import fs from 'node:fs/promises';
import http from 'node:http';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const EXE = process.platform === 'win32' ? '.exe' : '';
// The newer of the release and debug builds, unless AOS_SERVER_BIN names one.
const SERVER = process.env.AOS_SERVER_BIN || ['release', 'debug']
    .map((p) => path.join(ROOT, 'target', p, `amazon-order-sync${EXE}`))
    .filter((p) => fsSync.existsSync(p))
    .sort((a, b) => fsSync.statSync(b).mtimeMs - fsSync.statSync(a).mtimeMs)[0];
if (!SERVER) throw new Error('Build the server first (cargo build --release), or set AOS_SERVER_BIN.');
const OUT = path.join(ROOT, 'docs', 'samples');
const PAGE = path.join(ROOT, 'docs', 'index.html');

const SAMPLES_DOC = path.join(ROOT, 'docs', 'USAGE.md');

// Replace what sits between <!-- name:begin --> and <!-- name:end --> in a file.
async function fill(file, parts) {
    const old = await fs.readFile(file, 'utf8');
    let text = old;
    for (const [name, body] of parts) {
        const begin = `<!-- ${name}:begin -->`, end = `<!-- ${name}:end -->`;
        const a = text.indexOf(begin), b = text.indexOf(end);
        if (a === -1 || b < a) throw new Error(`${path.relative(ROOT, file)} has no ${begin} ... ${end}`);
        text = text.slice(0, a + begin.length) + '\n' + body + text.slice(b);
    }
    if (text !== old) await fs.writeFile(file, text);
}

const freePort = () => new Promise((ok, fail) => {
    const s = net.createServer().once('error', fail);
    s.listen(0, '127.0.0.1', () => { const { port } = s.address(); s.close(() => ok(port)); });
});

async function walk(dir) {
    const out = [];
    for (const e of await fs.readdir(dir, { withFileTypes: true })) {
        const p = path.join(dir, e.name);
        if (e.isDirectory()) out.push(...await walk(p)); else out.push(p);
    }
    return out.sort();
}

const { orders } = JSON.parse(await fs.readFile(path.join(ROOT, 'tools', 'samples.json'), 'utf8'));
const tmp = await fs.mkdtemp(path.join(os.tmpdir(), 'aos-samples-'));
const notes = path.join(tmp, 'AmazonOrders');
// The illustrations are fixtures as well as the images linked from the public notes.
const assets = new Map();
for (const { items } of orders) {
    for (const { asin } of items) {
        if (!/^[A-Z0-9]{10}$/.test(asin)) throw new Error('Invalid sample ASIN');
        const key = `${asin}.png`;
        assets.set(key, await fs.readFile(path.join(OUT, 'Orders', 'assets', key)));
    }
}
const images = http.createServer((req, res) => {
    const file = req.url.match(/^\/images\/I\/([A-Z0-9]{10}\.png)$/)?.[1];
    const image = assets.get(file);
    if (!image) { res.writeHead(404); res.end(); return; }
    res.writeHead(200, { 'Content-Type': 'image/png', 'Content-Length': image.length });
    res.end(image);
});
await new Promise((ok) => images.listen(0, '127.0.0.1', ok));
const imageBase = `http://127.0.0.1:${images.address().port}/images/I`;

const port = await freePort();
const config = path.join(tmp, 'config.json');
await fs.writeFile(config, JSON.stringify({ notesPath: notes, geminiApiKey: '', port, notificationsEnabled: false }));
const env = { ...process.env, AMAZON_SYNC_CONFIG: config, GEMINI_API_KEY: '' };
const child = spawn(SERVER, ['serve'], { env, stdio: ['ignore', 'pipe', 'pipe'] });
let log = '';
child.stdout.on('data', (d) => { log += d; });
child.stderr.on('data', (d) => { log += d; });
const exited = new Promise((ok) => child.once('exit', ok));
const base = `http://127.0.0.1:${port}`;

try {
    for (let i = 0; ; i++) {
        try { if ((await fetch(`${base}/api/health`)).ok) break; } catch { /* not up yet */ }
        if (i > 100) throw new Error(`the server did not start:\n${log}`);
        await new Promise((ok) => setTimeout(ok, 100));
    }
    for (const order of orders) {
        const body = JSON.stringify(order).replaceAll('{images}', imageBase);
        const res = await fetch(`${base}/api/sync`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body });
        if (!res.ok) throw new Error(`POST /api/sync ${order.order_id}: ${res.status} ${await res.text()}`);
    }
    await fetch(`${base}/api/shutdown`, { method: 'POST' }).catch(() => {});
    await Promise.race([exited, new Promise((ok) => setTimeout(ok, 5000))]);

    // Verify the server saved every expected thumbnail byte for byte. Keep
    // the input illustrations in place while refreshing the Markdown files.
    for (const [name, bytes] of assets) {
        const cached = await fs.readFile(path.join(notes, 'Orders', 'assets', name));
        if (!cached.equals(bytes)) throw new Error(`Unexpected cached image: ${name}`);
    }
    // The notes and their pictures. The app's own records start with a dot.
    const written = (await walk(notes)).map((f) => path.relative(notes, f).split(path.sep).join('/')).filter((f) => !f.startsWith('.'));
    for (const rel of written.filter((f) => f.endsWith('.md'))) {
        await fs.mkdir(path.dirname(path.join(OUT, rel)), { recursive: true });
        await fs.copyFile(path.join(notes, rel), path.join(OUT, rel));
    }
    await fs.writeFile(path.join(OUT, 'files.txt'), written.join('\n') + '\n');
    console.log(`wrote docs/samples/ (${written.length} files written by the server)`);

    // The page's slips, notes and file list, and the usage guide's file list and item, between markers.
    const md = {};
    for (const rel of written.filter((f) => f.endsWith('.md'))) md[rel] = await fs.readFile(path.join(notes, rel), 'utf8');
    const { render, tree } = await import('./page-samples.mjs');
    const first = orders[0];
    const note0 = md[Object.keys(md).find((k) => k.endsWith(`/Order-${first.order_id}.md`))];
    const posted = first.items.find((it) => it.is_reviewed && it.review_title);
    const itemStart = note0.indexOf(`### ${posted.name}`);
    const from = note0.indexOf('#### Features', itemStart);
    const to = note0.indexOf('\n---\n', from) + 5;
    if (itemStart < 0 || from < 0 || to <= from) throw new Error('Posted review example is missing');
    await fill(PAGE, [['samples', render(orders, md)], ['files', tree(written)]]);
    await fill(SAMPLES_DOC, [
        ['sample-files', '```text\n' + written.map((f) => `~/AmazonOrders/${f}`).join('\n') + '\n```\n'],
        ['sample-item', '```markdown\n' + note0.slice(from, to) + '```\n'],
    ]);
    console.log('wrote the samples into docs/index.html and docs/USAGE.md');
} finally {
    if (child.exitCode === null) child.kill();
    images.close();
    await fs.rm(tmp, { recursive: true, force: true }).catch(() => {});
}
