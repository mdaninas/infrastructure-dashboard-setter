// Opens the dashboard in a real browser with a mock model and mock Google Cloud answers.
// Needs playwright-core and axe-core in BROWSER_TOOLS, and Chrome or the browser in CHROME_PATH.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import { createRequire } from 'node:module';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';

const root = path.resolve(import.meta.dirname, '..');
const tools = createRequire(path.resolve(process.env.BROWSER_TOOLS || root, 'package.json'));
const { chromium } = tools('playwright-core');
const axe = fs.readFileSync(tools.resolve('axe-core/axe.min.js'), 'utf8');
const shots = process.env.SCREENSHOTS;
const password = 'browser-test-password';
const suffix = process.platform === 'win32' ? '.exe' : '';

const freePort = () => new Promise((resolve) => {
  const server = net.createServer().listen(0, '127.0.0.1', () => {
    const { port } = server.address();
    server.close(() => resolve(port));
  });
});
const [port, mockPort] = [await freePort(), await freePort()];
const base = 'http://127.0.0.1:' + port;
const data = fs.mkdtempSync(path.join(os.tmpdir(), 'llm-browser-'));
const env = { ...process.env, BIND: '127.0.0.1:' + port, MOCK_BIND: '127.0.0.1:' + mockPort, DATA_DIR: data, APP_PASSWORD: password };
const servers = ['llm-dashboard', 'examples/mock_llm'].map((name) =>
  spawn(path.join(root, 'target/debug', name + suffix), { env, cwd: data, stdio: 'ignore' }));

const vm = (change) => ({
  id: '0123456789abcdef', project: 'demo-project', name: 'qwen-chat', zone: 'asia-southeast2-a', machine: 'e2-standard-4',
  disk: 30, model: 'Qwen/Qwen3-1.7B-GGUF', task: 'chat', image: '', status: 'ready', message: 'Terhubung melalui IAP.',
  created_at: 1798000000, monitoring: 0, max_run: 28800, started: '2026-12-29T01:00:00Z', context: 8192, idle: 3600,
  spot: 0, provisioned: 1, retrying: 0, provider_id: null, ...change
});
const vms = [
  vm({ spot: 1 }),
  vm({ id: '1123456789abcdef', name: 'gagal-vm', status: 'failed', message: 'Unduhan model gagal.' }),
  vm({ id: '2123456789abcdef', name: 'mati-vm', status: 'stopped', message: 'Disk tetap tersimpan dan ditagih.' }),
  vm({ id: '3123456789abcdef', name: 'baru-vm', status: 'downloading', message: '' })
];
const instances = ['RUNNING', 'TERMINATED', 'STAGING'].map((status, i) => ({
  name: ['qwen-chat', 'mati-vm', 'lain'][i], zone: 'asia-southeast2-a', machine: 'e2-standard-4', status,
  created: '2026-12-20T01:00:00Z', started: '2026-12-29T01:00:00Z', max_run: 28800, deletes: false, spot: false,
  disk_gb: 30, public_ip: true, gpus: []
}));
const log = ['kernel: boot', 'google_metadata_script_runner[812]: startup-script: Mengunduh model',
  'google_metadata_script_runner[812]: startup-script: no space left on device'];

let browser;
async function main() {
  for (let i = 0; ; i++) {
    if (await fetch(base + '/api/health').then((r) => r.ok, () => false)) break;
    assert.ok(i < 100, 'The dashboard did not start.');
    await new Promise((done) => setTimeout(done, 100));
  }
  const executablePath = process.env.CHROME_PATH;
  browser = await chromium.launch({ ...(executablePath ? { executablePath } : { channel: 'chrome' }), args: ['--no-sandbox'] });
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 }, locale: 'id-ID' });
  context.setDefaultTimeout(10000);
  await context.route('**/api/cloud/vms', async (route) => {
    const response = await route.fetch();
    const body = await response.json();
    await route.fulfill({ json: { ...body, project: 'demo-project', account: 'dev@example.com', deployments: vms } });
  });
  await context.route('**/api/cloud/vms/*/log', (route) => route.fulfill({ json: { lines: log } }));
  await context.route('**/api/cloud/vm-check', (route) => route.fulfill({ json: {
    rates: { compute: 0.13, gpu: 0, disk: 0.14, ipv4: 0.005 }, price_error: null, quota: null, quota_error: null,
    can_enable: false, checked_at: 1798000000
  } }));
  await context.route('**/api/cloud/instances*', (route) =>
    route.fulfill({ json: { project: 'demo-project', source: 'shell', instances } }));

  const page = await context.newPage();
  const errors = [];
  const listen = (tab) => {
    tab.on('pageerror', (e) => errors.push(e.message));
    // A refused stale message is an expected 409.
    tab.on('console', (m) => m.type() === 'error' && !m.text().includes('409') && errors.push(m.text()));
  };
  listen(page);
  const scan = async (name) => {
    await page.locator('.loading').waitFor({ state: 'detached' });
    await page.waitForTimeout(300);
    if (shots) await page.screenshot({ path: path.join(shots, name + '.png') });
    // The page policy blocks injected scripts, so this runs through the debugger.
    if (!(await page.evaluate(() => Boolean(window.axe)))) await page.evaluate(axe);
    const { problems, overflow } = await page.evaluate(async () => {
      const result = await window.axe.run(document, { runOnly: ['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa'] });
      return {
        problems: result.violations.map((v) => v.id + ': ' + v.nodes[0].html.slice(0, 160)),
        overflow: document.documentElement.scrollWidth - innerWidth
      };
    });
    assert.deepEqual(problems, [], name);
    assert.ok(overflow <= 0, name + ' scrolls sideways');
  };
  const call = (route, method = 'GET', body) => page.evaluate(async ([route, method, body]) => {
    const headers = body ? { 'Content-Type': 'application/json' } : {};
    const response = await fetch('/api' + route, { method, headers, body: body && JSON.stringify(body) });
    if (!response.ok) throw new Error(route + ': ' + (await response.text()));
    return response.json();
  }, [route, method, body]);

  await page.goto(base);
  await page.locator('.login input').waitFor();
  await scan('login');
  await page.fill('.login input', password);
  await page.click('.login button[type=submit]');
  await page.locator('.mainnav').waitFor();
  await call('/providers', 'POST', { id: 'mock', name: 'Simulasi', base_url: `http://127.0.0.1:${mockPort}/v1`, models: ['mock-chat'] });

  for (const [theme, width, height] of [['Gelap', 1280, 800], ['Terang', 390, 844]]) {
    await page.setViewportSize({ width, height });
    await page.goto(base + '/#settings');
    await page.click(`.theme-options button:has-text("${theme}")`);
    for (const name of ['instances', 'native', 'llm', 'providers', 'chat', 'server', 'settings']) {
      await page.goto(base + '/#' + name);
      await scan(theme.toLowerCase() + '-' + name);
    }
  }
  await page.setViewportSize({ width: 1280, height: 800 });
  console.log('Pages, themes and accessibility: ok');

  // The startup log, a VM that finishes, and the Spot choice.
  await page.goto(base + '/#llm');
  const failed = page.locator('.cloud-row', { hasText: 'gagal-vm' });
  await failed.getByRole('button', { name: 'Lihat log' }).click();
  await page.locator('.vm-log', { hasText: 'no space left on device' }).waitFor();
  assert.ok(!(await page.textContent('.vm-log')).includes('kernel'));
  await page.getByLabel('Tampilkan semua baris').check();
  assert.ok((await page.textContent('.vm-log')).includes('kernel: boot'));
  await scan('log');
  await page.locator('dialog').getByRole('button', { name: 'Tutup' }).click();
  await page.waitForTimeout(500);
  vms[3] = vm({ id: '3123456789abcdef', name: 'baru-vm' });
  await page.locator('.notice', { hasText: 'VM baru-vm siap dipakai' }).waitFor({ timeout: 25000 });
  await page.getByRole('button', { name: 'Buat VM & deploy model' }).click();
  await page.locator('.vm-estimate .vm-prices').waitFor();
  await page.getByLabel(/Pakai Spot VM/).check();
  await page.locator('.vm-estimate', { hasText: 'batas atas' }).waitFor();
  await scan('spot');
  await page.keyboard.press('Escape');
  console.log('Startup log, ready notice and Spot: ok');

  // Two tabs with the same chat. The one that is behind must not replace the other's messages.
  const { id } = await call('/conversations', 'POST', {
    title: 'Resep mingguan', provider_id: 'mock', model: 'mock-chat',
    messages: [{ role: 'user', content: 'awal' }, { role: 'assistant', content: 'ok', model: 'mock-chat' }]
  });
  const messages = async () => (await call('/conversations/' + id)).messages;
  const tabs = [await context.newPage(), await context.newPage()];
  for (const tab of tabs) {
    listen(tab);
    await tab.goto(base + '/#chat/' + id);
    await tab.locator('.message').nth(1).waitFor();
  }
  const ask = async (tab, text) => {
    await tab.fill('.chat-input', text);
    await tab.click('.chat-send');
  };
  const answered = async (tab, count) => {
    await tab.locator('.message').nth(count - 1).waitFor();
    await tab.locator('.chat-send[title="Kirim pesan"]').waitFor();
  };
  const [first, second] = tabs;
  await ask(first, 'soto dari tab pertama');
  await answered(first, 4);
  await ask(second, 'pesan dari tab kedua');
  await second.locator('.notice', { hasText: 'berubah di tab lain' }).waitFor();
  await answered(second, 4);
  assert.equal(await second.inputValue('.chat-input'), 'pesan dari tab kedua');
  if (shots) await second.screenshot({ path: path.join(shots, 'dua-tab.png') });
  assert.deepEqual((await messages()).filter((m) => m.role === 'user').map((m) => m.content), ['awal', 'soto dari tab pertama']);
  await second.click('.chat-send');
  await answered(second, 6);
  assert.equal((await messages()).length, 6);
  // A new answer to the same question keeps the count, and the other tab still notices.
  await first.reload();
  await first.locator('.message').nth(5).waitFor();
  await second.getByRole('button', { name: 'Edit dan kirim ulang' }).last().click();
  await second.fill('dialog textarea', 'pesan yang diganti');
  await second.getByRole('button', { name: 'Kirim ulang', exact: true }).click();
  await second.locator('.message', { hasText: 'pesan yang diganti' }).first().waitFor();
  await answered(second, 6);
  const before = await messages();
  assert.equal(before.length, 6);
  await ask(first, 'terlambat');
  await first.locator('.notice', { hasText: 'berubah di tab lain' }).waitFor();
  assert.deepEqual(await messages(), before);
  console.log('Two tabs: ok');

  // Search in message text, and pinning.
  await call('/conversations', 'POST', { title: 'Lebih baru', provider_id: 'mock', model: 'mock-chat', messages: [] });
  await page.goto(base + '/#chat/' + id);
  await page.locator('.message').nth(5).waitFor();
  await page.keyboard.press('Control+k');
  await page.fill('#history-search', 'SOTO');
  await page.locator('.history-link small', { hasText: 'soto dari tab pertama' }).waitFor();
  assert.equal(await page.locator('.history-link').count(), 1);
  await scan('cari');
  await page.fill('#history-search', 'tidak ada di mana pun');
  await page.locator('.history-empty', { hasText: 'Riwayat tidak ditemukan' }).waitFor();
  await page.keyboard.press('Escape');
  const top = page.locator('.history-link').first();
  await page.getByRole('button', { name: 'Kelola percakapan' }).click();
  await page.getByRole('button', { name: 'Sematkan di atas' }).click();
  await top.locator('.history-pin').waitFor();
  assert.ok((await top.textContent()).includes('Resep mingguan'));
  await scan('sematkan');
  console.log('Search and pin: ok');
  assert.deepEqual([...new Set(errors)], [], 'Browser errors');
}

try {
  await main();
  console.log('Browser test passed.');
} finally {
  await browser?.close();
  servers.forEach((server) => server.kill());
  await Promise.all(servers.map((server) => server.exitCode ?? new Promise((done) => server.once('exit', done))));
  fs.rmSync(data, { recursive: true, force: true });
}
