import { api, el, icon, num, group, button, field, opt, dialog, idPath, notify, httpLink, chips, copyText, guarded, pause, statusPill } from '../ui.js';
import { alertsOffer } from '../alerts.js';
import { clearCatalog } from '../models.js';
import { gpuQuotaDialog, quotaWarning } from './gpu-quota.js';

const route = '/cloud/vms';
const stages = {
  authorizing: 'Sinkronisasi Hugging Face',
  creating: 'Membuat VM', drivers: 'Menyiapkan driver GPU', installing: 'Memasang dependensi', downloading: 'Mengunduh model',
  starting: 'Menjalankan inferensi', ready: 'Siap', stopping: 'Mematikan VM', stopped: 'Mati',
  checking: 'Memeriksa koneksi', deleting: 'Menghapus VM', failed: 'Gagal'
};
const steps = ['creating', 'drivers', 'installing', 'authorizing', 'downloading', 'starting', 'ready'];
export const labels = { start: 'Nyalakan', stop: 'Matikan', delete: 'Hapus VM', retry: 'Coba lagi', move: 'Coba zona lain' };
const tasks = { chat: 'Chat teks', vision: 'Chat multimodal', speech: 'Transkripsi suara',
  seq2seq: 'Generasi teks', classification: 'Klasifikasi teks', 'image-classification': 'Klasifikasi gambar', embedding: 'Embedding teks' };

export const inRegion = (c, region) => c.zones.some(zone => zone.startsWith(region + '-'));
const choices = (data, mode) => data.options.filter(c =>
  mode === 'auto' || (mode === 'gpu' ? !!c.gpu : !c.gpu));

export function recommend(data, mode = 'auto', region = '') {
  const available = choices(data, mode).filter(c => !region || inRegion(c, region));
  if (mode === 'cpu') {
    // The planner already filters by RAM. Give larger GGUF models more cores for inference.
    const cores = data.weights <= 1.5 ? 2 : data.weights <= 3 ? 4 : data.weights <= 8 ? 8 : 16;
    return available.find(c => c.cpu >= cores) || available[0];
  }
  const wantGpu = mode === 'gpu' || (mode === 'auto' && (data.format === 'Safetensors' || data.weights > 3));
  // Options are ordered by proximity (Jakarta first) and then by machine size.
  return available.find(c => Boolean(c.gpu) === wantGpu) || available[0];
}

export function needsCpuAlternative(machine, check) {
  return !!machine?.gpu && !check?.quota_error && check?.quota?.remaining === 0;
}

const gpus = [['NVIDIA T4', 16], ['NVIDIA L4', 24], ['NVIDIA A100', 40]];

// Compare what the planner says the model needs with the memory of the chosen machine.
export function memoryFit(plan, machine) {
  const [need, have] = machine.gpu ? [plan.vram, machine.vram] : [plan.ram, machine.ram];
  return { need, have, unit: machine.gpu ? 'VRAM' : 'RAM', spare: have - need, fits: have >= need };
}

// The planner only offers machines that can run the model, so a missing GPU is too small or unsupported.
export function gpuFits(plan) {
  return gpus.map(([gpu, vram]) => ({ gpu, vram,
    state: plan.options.some(c => c.gpu === gpu) ? 'Cukup' : vram <= plan.vram ? 'Kurang' : 'Tidak didukung' }));
}

export function modelRuntime(plan) {
  if (plan.format === 'GGUF') return plan.task === 'vision' ? 'llama.cpp' : 'Ollama';
  return ['chat', 'vision', 'speech'].includes(plan.task || 'chat') ? 'vLLM' : 'Transformers';
}

function ggufChatInfo(plan) {
  if (plan.task !== 'vision') return 'GGUF ini hanya menerima teks.';
  const projector = plan.projector ? 'Proyektor gambar · ' + plan.projector + ' · ' : '';
  return projector + 'Tempel gambar di chat dengan Ctrl+V.';
}

export function vmCost(machine, disk, rates) {
  // The planner supplies a regional machine rate for previews and CPU GGUF estimates.
  const diskMonth = disk * (rates ? rates.disk : (inRegion(machine, 'us-central1') ? 0.10 : 0.14));
  const hourly = (rates ? rates.compute + rates.gpu + rates.ipv4 : machine.rate + 0.005) + diskMonth / 730;
  return { diskMonth, hourly };
}

// Estimate for a VM in the inventory from the dashboard's regional rates. Null when the machine is unknown.
export function runningCost(vm, options) {
  const machine = options.find(c => c.machine === vm.machine && c.zones.includes(vm.zone));
  // N1 machines are priced with one T4, the only GPU this dashboard attaches to them.
  const matches = !machine?.machine.startsWith('n1-') || vm.gpus.join() === '1 nvidia-tesla-t4';
  if (!machine || !matches || vm.spot) return null;
  const { hourly, diskMonth } = vmCost(machine, vm.disk_gb);
  if (['TERMINATED', 'SUSPENDED'].includes(vm.status)) return diskMonth / 730;
  return hourly - (vm.public_ip ? 0 : 0.005);
}

const runLimits = [[0, 'Tanpa batas'], [3600, '1 jam'], [7200, '2 jam'], [14400, '4 jam'], [28800, '8 jam'],
  [43200, '12 jam'], [86400, '1 hari'], [259200, '3 hari'], [604800, '7 hari']];

export function limitText(seconds) {
  const known = runLimits.find(([value]) => value === seconds);
  return known ? known[1] : num(seconds / 3600, 1) + ' jam';
}

export function limitSelect(selected) {
  // A limit set in the Google Cloud console may not be in the list.
  const extra = runLimits.some(([value]) => value === selected) ? [] : [[selected, limitText(selected)]];
  return el('select', {}, [...runLimits, ...extra].map(([value, label]) => opt(value, label, value === selected)));
}

export const limitField = select => field('Mati otomatis setelah menyala', select,
  'Google mematikan VM setelah waktu ini, walau dashboard ditutup. Data di disk tetap ada, dan hitungan mulai lagi setiap kali VM dinyalakan.');

const idleTimes = [[0, 'Tidak'], [900, '15 menit'], [1800, '30 menit'], [3600, '1 jam'], [7200, '2 jam'], [14400, '4 jam']];

export function idleText(seconds) {
  const known = idleTimes.find(([value]) => value && value === seconds);
  return known ? known[1] : seconds > 0 ? num(seconds / 60) + ' menit' : '';
}

export const idleSelect = selected => el('select', {}, idleTimes.map(([value, label]) => opt(value, label, value === selected)));

export const idleField = select => field('Mati jika tidak dipakai', select,
  'VM mati sendiri kalau tidak ada chat atau panggilan API selama waktu ini, walau dashboard ditutup.');

// VMs from before the choice was added hold the shortest context.
export const contextOf = row => row.context || (row.task === 'vision' ? 4096 : row.task === 'chat' ? 2048 : 0);

// Google counts from the last start. Null while there is no limit or no start time.
export function stopTime(started, seconds) {
  const start = Date.parse(started);
  return seconds > 0 && Number.isFinite(start) ? new Date(start + seconds * 1000) : null;
}

export function stopLabel(started, seconds, deletes = false) {
  const time = stopTime(started, seconds);
  return time && (deletes ? 'Dihapus otomatis ' : 'Mati otomatis ') +
    time.toLocaleString('id-ID', { day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' });
}

export function limitCost(cost, seconds) {
  return seconds > 0 ? el('small', {}, 'Sekali menyala paling lama ' + limitText(seconds) + ' ≈ US$' +
    (cost.hourly * seconds / 3600).toFixed(2) + '.') : null;
}

export function apiExamples(row, key) {
  const speech = row.task === 'speech';
  return {
    tunnel: 'gcloud compute start-iap-tunnel ' + row.name + ' 11435 --local-host-port=localhost:11435 --zone=' +
      row.zone + ' --project=' + row.project,
    url: 'http://localhost:11435/v1',
    python: 'from openai import OpenAI\n\n' +
      'client = OpenAI(base_url="http://localhost:11435/v1", api_key="' + key + '")\n' +
      (speech ? 'with open("audio.wav", "rb") as audio:\n' +
        '    result = client.audio.transcriptions.create(model="' + row.model + '", file=audio)\nprint(result.text)'
        : 'reply = client.chat.completions.create(\n    model="' + row.model + '",\n' +
          '    messages=[{"role": "user", "content": "Halo!"}],\n)\nprint(reply.choices[0].message.content)')
  };
}

// The key is fetched only when the user asks for it.
function apiDialog(row, signal) {
  const hidden = 'KUNCI_API';
  let key = '';
  const { tunnel, url } = apiExamples(row, hidden);
  const code = el('pre', { class: 'vm-ssh' });
  const secret = el('code', { class: 'vm-ssh' });
  const draw = () => {
    secret.textContent = key || '••••••••••••';
    code.textContent = apiExamples(row, key || hidden).python;
    reveal.hidden = !!key;
    ask.hidden = !!key;
  };
  const login = el('input', { type: 'password', autocomplete: 'current-password' });
  const ask = field('Password dashboard', login, 'Diminta sebelum kunci ditampilkan atau disalin.');
  const load = async () => {
    if (!key && !login.value) {
      login.focus();
      throw new Error('Masukkan password dashboard dulu.');
    }
    key ||= (await api(route + '/' + idPath(row.id) + '/key',
      { method: 'POST', body: { login_password: login.value }, signal })).key;
    login.value = '';
    draw();
  };
  const reveal = button('Tampilkan kunci', null, () => guarded(load), 'small');
  const copy = (label, text, message) => button(label, 'copy', () => guarded(async () => copyText(await text(), message)), 'small');
  draw();
  const modal = dialog('Pakai lewat API · ' + row.name, el('div', { class: 'stack' },
    el('p', { class: 'muted' }, 'Model ini memakai format API OpenAI, jadi bisa dipanggil dari aplikasi atau skrip Anda.'),
    el('h3', {}, '1. Buka koneksi'),
    el('p', {}, 'Jalankan di komputer yang memakai model, lalu biarkan terbuka. Komputer itu perlu ',
      httpLink('https://docs.cloud.google.com/sdk/docs/install', 'gcloud CLI'), ' dengan akun yang punya akses ke project ini.'),
    el('code', { class: 'vm-ssh' }, tunnel),
    group(copy('Salin perintah', () => tunnel, 'Perintah koneksi disalin.')),
    el('h3', {}, '2. Isi di aplikasi Anda'),
    el('dl', { class: 'facts' }, [['Base URL', url], ['Model', row.model]].flatMap(([k, v]) => [el('dt', {}, k), el('dd', {}, v)])),
    el('p', {}, 'API key'), secret, ask,
    group(reveal, copy('Salin kunci', async () => { await load(); return key; }, 'API key disalin.')),
    el('small', {}, 'Kunci hanya berlaku untuk VM ini dan hanya berguna lewat koneksi di langkah 1. Jangan simpan di kode yang dibagikan.'),
    el('h3', {}, 'Contoh Python'), code,
    group(copy('Salin contoh', async () => { await load(); return apiExamples(row, key).python; }, 'Contoh kode disalin beserta kuncinya.'))));
  modal.classList.add('vm-dialog');
  signal.addEventListener('abort', () => modal.close(), { once: true });
}

export function vmPricing(machine, check, format) {
  // A failed project/login check is different from a successful check with no SKU prices.
  if (!check || check.error) return null;
  const { rates } = check;
  if (rates && [rates.compute, rates.disk, rates.ipv4].every(n => Number.isFinite(n) && n > 0)
      && Number.isFinite(rates.gpu) && rates.gpu >= 0) return 'gcp';
  if (['GGUF', 'native'].includes(format) && machine.gpu === '' && (check.price_error || rates === null)
      && !check.quota_error && Number.isFinite(machine.rate) && machine.rate > 0) return 'local';
  return null;
}

// Shared by both VM forms. The server creates the account only when this is checked.
export const agentOption = (input, note = '') => el('label', { class: 'check cloud-consent' }, input,
  el('span', {}, 'Pasang Ops Agent untuk monitoring lengkap',
    el('small', { class: 'option-note' }, 'Menampilkan ruang disk, memori, dan GPU di halaman monitoring. ' +
      'Dashboard membuat service account llmd-monitoring yang hanya bisa mengirim metrik, dan mengaktifkan API IAM, ' +
      'Resource Manager, dan Monitoring. ' + note)));

export const spotOption = input => el('label', { class: 'check cloud-consent' }, input,
  el('span', {}, 'Pakai Spot VM supaya lebih murah',
    el('small', { class: 'option-note' }, 'Diskon hingga 91%, tetapi Google bisa mematikan VM kapan saja dan stoknya bisa habis. ' +
      'Disk tetap ada dan VM bisa dinyalakan lagi saat stok tersedia. Batas waktu menyala tidak bisa diubah setelah VM dibuat.')));

export const spotCost = 'Harga di atas adalah harga normal, jadi batas atasnya. Harga Spot lebih rendah dan berubah-ubah.';

// Lines of the startup script without the prefix that Google adds. All lines when there are none.
export function scriptLines(lines) {
  const own = lines.map(line => /startup-script(?:-url)?: ?(.*)$/.exec(line)?.[1]).filter(line => line != null);
  return own.length ? own : lines;
}

// What the VM wrote while it started. Follows along until the setup ends or the dialog closes.
export function logDialog(row, signal) {
  const all = el('input', { type: 'checkbox', onchange: () => draw(true) });
  const text = el('pre', { class: 'vm-ssh vm-log', tabindex: '0', role: 'region', 'aria-label': 'Log startup' });
  const status = el('p', { class: 'muted', role: 'status' }, 'Memuat log…');
  let lines = [];
  function draw(end) {
    const atEnd = end || text.scrollHeight - text.scrollTop - text.clientHeight < 40;
    text.textContent = (all.checked ? lines : scriptLines(lines)).join('\n');
    text.hidden = !lines.length;
    if (atEnd) text.scrollTop = text.scrollHeight;
  }
  async function load(end = false) {
    try {
      ({ lines } = await api(route + '/' + idPath(row.id) + '/log', { signal }));
      status.textContent = lines.length ? 'Diperbarui ' + new Date().toLocaleTimeString('id-ID') + '. Bagian terbaru ada di bawah.'
        : 'VM belum menulis log. Tunggu sebentar, lalu segarkan.';
      status.className = 'muted';
    } catch (err) {
      if (signal.aborted) return;
      status.textContent = err.message;
      status.className = 'inline-error';
    }
    draw(end);
  }
  const modal = dialog('Log startup · ' + row.name, el('div', { class: 'stack' }, status, text,
    el('label', { class: 'check' }, all, 'Tampilkan semua baris, termasuk dari sistem operasi'),
    group(button('Segarkan', 'refresh', () => load(), 'small'),
      button('Salin log', 'copy', () => guarded(() => copyText(text.textContent, 'Log disalin.')), 'small'))));
  modal.classList.add('vm-dialog');
  signal.addEventListener('abort', () => modal.close(), { once: true });
  (async () => {
    await load(true);
    while (modal.open && !['ready', 'failed', 'stopped'].includes(row.status)) {
      await pause(5000, signal);
      if (modal.open && !signal.aborted && !document.hidden) await load();
      if (signal.aborted) return;
    }
  })();
}

export function readyToDeploy(machine, check, access, format) {
  return (!access || access.allowed === true) && !!vmPricing(machine, check, format)
    && (!machine.gpu || (!check.quota_error && check.quota?.remaining >= 1));
}

// Google had no machine left in the first zone. The server lists the others, nearest first.
export const zoneChoices = row => row.zones.map(({ id, region, rate }) =>
  [id, region + ' · ' + id + ' · ≈ US$' + vmCost({ rate, zones: [id] }, row.disk).hourly.toFixed(3) + '/jam']);

// Stays in the same region when it can, but not in the zone that just failed.
const zoneSelect = row => el('select', {}, zoneChoices(row).map(([id, label], i) =>
  opt(id, label, row.zones.findIndex(z => z.id.slice(0, -2) === row.zone.slice(0, -2)) === i)));

// Start, stop, retry or delete any VM created by this dashboard.
export function powerDialog(row, action, { signal, done }) {
  const deleting = action === 'delete', native = row.task === 'native';
  const moving = action === 'move';
  const zone = moving ? zoneSelect(row) : null;
  const input = el('input', { required: true, autocomplete: 'off' });
  const limit = action === 'start' && !row.spot ? limitSelect(row.max_run) : null;
  // Null for plain VMs and for models deployed before this option.
  const idle = action === 'start' && row.idle != null ? idleSelect(row.idle) : null;
  const go = el('button', { type: 'submit', class: 'btn ' + (deleting ? 'danger' : 'primary'), disabled: deleting }, labels[action]);
  input.oninput = () => { go.disabled = input.value !== row.name; };
  const form = el('form', { class: 'stack' },
    el('p', {}, row.project, ' · ', row.zone, ' · ', row.machine),
    el('p', {}, deleting ? (native ? 'VM, seluruh isi disk boot, dan aturan firewall khusus akan dihapus permanen.'
        : 'VM, disk boot, aturan IAP khusus, dan koneksi model akan dihapus permanen.')
      : action === 'stop' ? (native ? 'Semua proses di VM berhenti.' : 'Model berhenti merespons.') + ' Biaya penyimpanan disk tetap berjalan.'
      : 'VM yang berjalan dikenai biaya komputasi, disk, dan jaringan.'),
    zone && field('Zona baru', zone, 'Harga adalah perkiraan per jam dan bisa berbeda antar-region. Stok di tiap zona berubah-ubah.'),
    idle && idleField(idle), limit && limitField(limit),
    deleting ? field('Ketik ' + row.name + ' untuk menghapus', input) : null, group(go));
  const modal = dialog(labels[action] + ' · ' + row.name, form);
  form.onsubmit = async event => {
    event.preventDefault();
    if (go.disabled || (deleting && input.value !== row.name)) return;
    go.disabled = input.disabled = true;
    try {
      await api(route + '/' + idPath(row.id) + '/' + (moving ? 'retry' : action),
        { method: 'POST', body: { confirm: true, name: row.name,
          max_run: limit && Number(limit.value), idle: idle && Number(idle.value),
          zone: zone?.value }, signal });
      modal.close();
      await done();
    } catch (err) { if (!signal.aborted) notify(err.message, true); }
    finally { go.disabled = input.disabled = false; }
  };
}

export function costDetails(cost, label, strong = false) {
  return [
    el(strong ? 'strong' : 'small', {}, label),
    el('div', { class: 'vm-prices' }, [['Jam', cost.hourly, 3], ['24 jam', cost.hourly * 24, 2], ['730 jam', cost.hourly * 730, 2]]
      .map(([unit, value, digits]) => el('div', {}, el('small', {}, unit), el('strong', {}, 'US$' + value.toFixed(digits))))),
    el('small', {}, 'Perkiraan termasuk mesin, IPv4 dan disk. Disk saat mati ≈ US$' + cost.diskMonth.toFixed(2) +
      '/bulan. Di luar transfer data, diskon dan pajak.')
  ];
}

export function quotaDetails(gpu, region, { regional, global, remaining, spot }) {
  const line = q => q.remaining + ' tersisa dari ' + q.limit + ' · ' + q.usage + ' terpakai';
  return el('div', { class: 'vm-quota' },
    el('strong', {}, 'Kuota ' + gpu + (spot ? ' Spot' : '') + ' · ' + remaining + ' tersedia'),
    el('small', {}, region + ' · ' + line(regional)),
    el('small', {}, 'Semua region · ' + line(global)));
}

export function computeModels(ctx) {
  const { signal } = ctx;
  const rows = el('div', { class: 'cloud-deployments' });
  const info = el('p', { class: 'muted' }, 'Memeriksa akun Cloud Shell…');
  const error = el('p', { class: 'inline-error', role: 'alert' });
  const create = button('Buat VM & deploy model', 'plus', open, 'primary');
  create.disabled = true;
  const section = el('section', { class: 'panel cloud-panel' },
    el('div', { class: 'section-head' }, el('div', {}, el('h2', {}, 'Model di Compute Engine'), info),
      group(button('Segarkan VM model', 'refresh', refresh, 'icon-only'), create)), error, rows);
  let catalog, timer, version = 0, signature;
  signal.addEventListener('abort', () => clearTimeout(timer), { once: true });
  const isBusy = r => !['ready', 'failed', 'stopped'].includes(r.status);
  function render(data) {
    catalog = data;
    create.disabled = false;
    info.textContent = data.project ? data.project + ' · ' + data.account + ' · CPU dan GPU melalui IAP'
      : 'Coba rekomendasi CPU dan GPU. Pembuatan VM hanya tersedia di Cloud Shell.';
    const next = data.deployments.map(r => r.id + '/' + r.status).join(',');
    if (signature !== undefined && next !== signature) {
      clearCatalog();
      ctx.fetchProviders().catch(() => {});
    }
    signature = next;
    rows.replaceChildren(...(data.deployments.length ? data.deployments.map(card)
      : [el('p', { class: 'cloud-empty' }, 'Belum ada model di Compute Engine.')]));
  }
  async function refresh() {
    const ticket = ++version;
    clearTimeout(timer);
    try {
      const data = await api(route, { signal });
      if (signal.aborted || version !== ticket) return;
      error.textContent = '';
      render(data);
    } catch (e) {
      if (!signal.aborted && version === ticket) error.textContent = e.message;
    } finally {
      if (!signal.aborted && version === ticket)
        timer = setTimeout(refresh, catalog?.deployments.some(isBusy) ? 3000 : 30000);
    }
  }
  function card(row) {
    const actions = group();
    const control = (action, kind = '') => button(labels[action], null, () => powerDialog(row, action, { signal, done: refresh }), 'small ' + kind);
    if (row.status !== 'deleting') {
      if (row.status === 'ready' || (row.status === 'stopped' && row.task !== 'speech')) actions.append(
        el('a', { class: 'btn small primary', href: '#instances/' + idPath(row.id) + (row.task === 'speech' ? '/transcribe' : '/chat') },
          row.task === 'speech' ? 'Transkripsi suara' : row.status === 'ready' ? 'Buka Chat' : 'Riwayat chat'));
      if (row.status === 'ready') actions.append(button('Pakai lewat API', 'provider', () => apiDialog(row, signal), 'small'));
      if (row.zones?.length) actions.append(control('move', 'primary'));
      if (row.status === 'failed') actions.append(control('retry'));
      if (row.status === 'stopped') actions.append(control('start'));
      else if (row.provisioned && row.status !== 'stopping') actions.append(control('stop'));
      if (row.provisioned && row.status !== 'stopped') actions.append(button('Lihat log', 'text', () => logDialog(row, signal), 'small'));
      if (isBusy(row)) actions.append(alertsOffer() ?? '');
      actions.append(button(labels.delete, 'trash',
        () => powerDialog(row, 'delete', { signal, done: refresh }), 'small icon-only quiet danger'));
    }
    const step = steps.indexOf(row.status);
    return el('article', { class: 'cloud-row' },
      el('div', { class: 'section-head' }, el('h3', {}, row.name),
        statusPill(row.status, stages[row.status])),
      el('p', { class: 'cloud-model' }, row.model),
      chips(row.project !== catalog.project && row.project, row.zone, row.machine, row.disk + ' GB', !!row.spot && 'Spot',
        row.task === 'vision' && 'Teks dan gambar', contextOf(row) && num(contextOf(row)) + ' token', row.monitoring && 'Ops Agent',
        row.idle > 0 && 'Mati jika ' + idleText(row.idle) + ' tidak dipakai',
        row.status !== 'stopped' && stopLabel(row.started, row.max_run)),
      step >= 0 && step < steps.length - 1
        ? el('div', { class: 'steps', role: 'progressbar', 'aria-label': stages[row.status],
          'aria-valuemin': 0, 'aria-valuemax': steps.length, 'aria-valuenow': step + 1 },
          steps.map((_, i) => el('span', { class: i < step ? 'done' : i === step ? 'now' : '' }))) : null,
      row.message ? el('p', { class: row.status === 'failed' ? 'inline-error' : 'muted' }, row.message) : null,
      row.status === 'failed' && row.provisioned ? el('p', { class: 'muted' }, row.retrying
        ? 'Dashboard terus mencoba menyambung dan membuka chat lagi begitu berhasil. VM mungkin masih dikenai biaya.'
        : 'Lihat log untuk mengetahui penyebabnya. VM mungkin masih dikenai biaya. Matikan lalu nyalakan kembali untuk mengulang instalasi, atau hapus jika selesai.') : null,
      actions);
  }
  function open() {
    const { project, account, models, regions } = catalog;
    const name = el('input', { required: true, maxlength: 63, value: 'llm-' + Date.now().toString(36),
      pattern: '[a-z]([a-z0-9\\-]{0,61}[a-z0-9])?', autocapitalize: 'none', spellcheck: 'false' });
    const link = el('input', { type: 'text', autocomplete: 'off', spellcheck: 'false', autocapitalize: 'none',
      placeholder: 'https://huggingface.co/Qwen/Qwen2.5-1.5B-Instruct', maxlength: 370 });
    const preset = el('select', {}, models.map(m => opt(m.id, m.id.split('/')[1].replace('-Instruct-GGUF', ' · GGUF'))),
      opt('', 'Link sendiri'));
    const mode = el('select', {}, opt('auto', 'Otomatis'), opt('gpu', 'GPU NVIDIA'), opt('cpu', 'CPU hemat'));
    const region = el('select'), zone = el('select'), machine = el('select');
    const disk = el('input', { type: 'number', max: 200, required: true });
    const plan = el('div', { class: 'vm-estimate', 'aria-live': 'polite' });
    const sizing = el('details', { class: 'vm-sizing' }); // Kept between redraws so it stays open.
    const alternative = el('section', { class: 'vm-cpu', hidden: true, 'aria-live': 'polite' });
    const hub = el('div', { class: 'vm-hub', hidden: true, 'aria-live': 'polite' });
    const limit = limitSelect(28800);
    const idle = idleSelect(3600);
    const context = el('select');
    const contextField = field('Panjang percakapan', context,
      'Batas gabungan pesan dan jawaban yang diingat model. 1.000 token kira-kira 1,5 halaman. Makin panjang, makin besar memori yang dibutuhkan.');
    const monitoring = el('input', { type: 'checkbox' });
    const spot = el('input', { type: 'checkbox', onchange: () => checkCloud() });
    const consent = el('input', { type: 'checkbox', required: true });
    const submit = el('button', { class: 'btn primary', type: 'submit', disabled: true }, 'Buat VM dan deploy');
    const advanced = el('details', { class: 'vm-advanced' }, el('summary', {}, 'Sesuaikan mesin, zona, dan disk'),
      field('Mesin', machine), el('div', { class: 'form-grid' }, field('Zona', zone), field('Disk boot (GB)', disk)));
    const form = el('form', { class: 'stack vm-form' },
      el('p', { class: 'muted' }, project ? project + ' · ' + account : 'Pratinjau biaya. Deploy tersedia saat dashboard berjalan di Cloud Shell.'),
      field('Link atau ID model Hugging Face', link, 'Tempel link model publik, gated, atau file GGUF.'),
      hub,
      el('div', { class: 'form-grid' }, field('Pilihan cepat', preset), field('Akselerasi', mode)),
      el('div', { class: 'form-grid' }, field('Nama VM', name), field('Region', region)),
      contextField, plan, alternative, idleField(idle), limitField(limit), advanced, spotOption(spot), agentOption(monitoring),
      project ? el('label', { class: 'check cloud-consent' }, consent,
        el('span', {}, 'Saya menyetujui biaya VM dan disk, aktivasi Compute Engine dan IAP serta firewall khusus IAP di jaringan default. Menutup dashboard tidak mematikan VM.')) : null,
      project ? group(submit) : null);
    const modal = dialog('Buat VM Compute Engine', form);
    modal.classList.add('vm-dialog');
    let wanted = 0; // Context the user picked. Zero leaves it to the planner.
    let saving = false, data, current, source, pending, request, check, checking, original;
    function cancel() {
      clearTimeout(pending);
      request?.abort();
      checking?.abort();
      check = null;
      alternative.hidden = true;
    }
    modal.addEventListener('close', cancel, { once: true });
    signal.addEventListener('abort', () => modal.close(), { once: true });
    function reset() {
      consent.checked = false;
      submit.disabled = true;
    }
    function renderHub() {
      const access = data.access;
      if (!access) return;
      hub.hidden = false;
      const token = el('input', { type: 'password', autocomplete: 'new-password', spellcheck: 'false',
        maxlength: 256, placeholder: 'hf_…', 'aria-label': 'Token baca Hugging Face' });
      const status = el('p', { class: 'inline-error', role: 'alert' });
      const save = button('Hubungkan & periksa', 'check', () => sync(false), 'small primary');
      const editor = el('div', { class: 'stack', hidden: access.allowed },
        field('Token baca Hugging Face', token, 'Gunakan token Read atau fine-grained dengan izin baca model ini. Token disimpan terenkripsi untuk pengguna dashboard ini.'),
        group(save, httpLink('https://huggingface.co/settings/tokens', 'Buat token')), status);
      const actions = group(button('Cek ulang akses', 'refresh', () => lookup(0), 'small'));
      if (access.allowed) actions.append(button('Ganti token', null, () => {
        editor.hidden = !editor.hidden;
        if (!editor.hidden) token.focus();
      }, 'small'));
      if (access.saved) actions.append(button('Hapus token Hub', null, () => {
        actions.replaceChildren(el('span', {}, 'Hapus token Hub dari dashboard? Token Provider tetap tersimpan.'),
          button('Ya, hapus', null, () => sync(true), 'small danger'), button('Batal', null, renderHub, 'small'));
      }, 'small'));
      const identity = access.account ? ' · @' + access.account + (access.saved ? '' : ' (Provider)') : '';
      hub.replaceChildren(el('strong', {}, 'Model gated' + identity),
        el('p', {}, access.message),
        access.allowed ? el('small', {}, 'Biarkan dashboard berjalan sampai unduhan dimulai.') :
          el('p', {}, httpLink('https://huggingface.co/' + data.repo, 'Minta akses atau setujui lisensi'),
            ' di Hugging Face dengan akun yang sama. Setelah disetujui, cek ulang akses.'),
        editor, actions);
      const controller = request;
      token.onkeydown = e => { if (e.key === 'Enter') { e.preventDefault(); save.click(); } };
      async function sync(remove) {
        if (!remove && !token.value.trim()) { status.textContent = 'Masukkan token baca terlebih dahulu.'; return; }
        if (!window.isSecureContext) { notify('Buka dashboard melalui HTTPS atau localhost.', true); return; }
        reset();
        const controls = [...hub.querySelectorAll('button,input')];
        controls.forEach(c => { c.disabled = true; });
        status.textContent = '';
        save.textContent = 'Memeriksa…';
        try {
          await api('/cloud/hf-hub', { ...(remove ? { method: 'DELETE' } :
            { method: 'POST', body: { token: token.value.trim() } }), signal: controller.signal });
          if (!controller.signal.aborted) lookup(0);
        } catch (err) {
          if (controller.signal.aborted) return;
          if (remove) notify(err.message, true);
          else status.textContent = err.message;
        } finally {
          token.value = '';
          controls.forEach(c => { c.disabled = false; });
          save.textContent = 'Hubungkan & periksa';
        }
      }
    }
    function useCpu(gguf, cpu, cpuZone) {
      original ??= { link: link.value, preset: preset.value, mode: mode.value, region: region.value,
        machine: current.machine, zone: zone.value, disk: disk.valueAsNumber, repo: data.repo, context: wanted };
      wanted = 0;
      if (data.format !== 'GGUF') {
        preset.value = '';
        link.value = 'https://huggingface.co/' + gguf.repo + '/blob/main/' + gguf.file;
      }
      mode.value = 'cpu';
      lookup(0, { region: region.value, machine: cpu.machine, zone: cpuZone }, gguf);
    }

    function restoreGpu() {
      const previous = original;
      original = null;
      link.value = previous.link;
      preset.value = previous.preset;
      mode.value = previous.mode;
      wanted = previous.context;
      lookup(0, previous);
    }

    async function showCpuAlternative(signal) {
      alternative.hidden = false;
      alternative.replaceChildren(el('strong', {}, 'Alternatif CPU'));
      if (data.access && !data.access.allowed) {
        alternative.append(el('p', {}, 'Verifikasi akses model di Hugging Face untuk mencari GGUF.'));
        return;
      }
      if (data.format !== 'GGUF' && !['chat', 'vision'].includes(data.task)) {
        alternative.append(el('p', {}, 'GGUF di CPU hanya tersedia untuk model chat. Pilih model lain atau periksa kuota GPU.'));
        return;
      }
      const status = el('p', { role: 'status' }, 'Mencari versi GGUF dari ' + data.repo + ' di Hugging Face…');
      alternative.append(status);
      const options = { method: 'POST', signal };
      try {
        const gguf = data.format === 'GGUF' ? data :
          await api('/cloud/vm-gguf', { ...options, body: { model: source } });
        if (signal.aborted) return;
        const cpu = recommend(gguf, 'cpu', region.value);
        if (!cpu || gguf.format !== 'GGUF') throw new Error('Belum ada mesin CPU yang cocok untuk GGUF ini di region pilihan.');
        const cpuZone = cpu.zones.includes(zone.value) ? zone.value : cpu.zones[0];
        const price = el('small', {}, 'Memeriksa harga CPU di GCP…');
        status.replaceWith(
          el('p', {}, httpLink('https://huggingface.co/' + gguf.repo, gguf.repo), ' · ', gguf.file),
          el('p', {}, modelRuntime(gguf), ' · ', (gguf.task === 'vision' ? 'Chat multimodal · ' : 'Chat teks · ') + num(gguf.context) + ' token'),
          el('small', {}, ggufChatInfo(gguf)),
          el('p', {}, cpu.machine + ' · ' + cpu.cpu + ' vCPU · ' + cpu.ram + ' GiB RAM · ' + cpu.disk + ' GB disk'),
          el('small', {}, cpuZone + ' · Bobot total ≈ ' + gguf.weights.toFixed(2) + ' GiB · RAM minimum ≈ ' + gguf.ram + ' GiB'),
          price,
          el('small', {}, 'Respons di CPU bisa lebih lambat.'),
          ...(gguf.access && !gguf.access.allowed ? [el('p', {}, 'Versi ini memerlukan izin Hugging Face sebelum deploy.')] : []),
          button('Gunakan GGUF di CPU', 'server', () => useCpu(gguf, cpu, cpuZone), 'primary small')
        );
        const cpuCheck = await api('/cloud/vm-check', {
          ...options, body: { project, machine: cpu.machine, zone: cpuZone }
        }).catch(() => null);
        if (signal.aborted) return;
        const pricing = vmPricing(cpu, cpuCheck, gguf.format);
        if (!pricing) {
          price.textContent = 'Harga CPU belum dapat diperiksa. Pilih CPU untuk mencoba lagi.';
          return;
        }
        const cost = vmCost(cpu, cpu.disk, pricing === 'gcp' ? cpuCheck.rates : null);
        price.textContent = (pricing === 'local' ? 'Estimasi lokal' : 'Estimasi GCP') +
          ' · US$' + cost.hourly.toFixed(3) + '/jam' +
          (pricing === 'local' ? ' · Bisa deploy tanpa mengaktifkan Cloud Billing API.' : '');
      } catch (err) {
        if (signal.aborted) return;
        status.textContent = err.message;
        alternative.append(button('Cari ulang GGUF', 'refresh', () => showCpuAlternative(signal), 'small'));
      }
    }

    async function checkCloud(enable = false) {
      checking?.abort();
      alternative.hidden = true;
      check = null;
      reset();
      display();
      if (!project || !current) return;
      const controller = checking = new AbortController();
      const options = { method: 'POST', signal: controller.signal };
      const body = { project, machine: current.machine, zone: zone.value, spot: spot.checked };
      try {
        if (enable) {
          plan.querySelector('.vm-check').textContent = 'Mengaktifkan API lalu memeriksa ulang…';
          await api('/cloud/vm-check/enable', { ...options, body: { project, confirm: true } });
        }
        const result = await api('/cloud/vm-check', { ...options, body });
        if (!controller.signal.aborted) check = result;
      } catch (err) {
        if (!controller.signal.aborted) check = { error: err.message };
      }
      if (controller.signal.aborted) return;
      display();
      if (needsCpuAlternative(current, check)) await showCpuAlternative(controller.signal);
    }
    function renderCheck(cost, pricing) {
      const result = el('div', { class: 'vm-check' });
      if (project && !check) {
        result.textContent = current.gpu ? 'Memeriksa harga dan kuota GPU di GCP…' : 'Mengambil harga dari GCP…';
        return result;
      }
      if (cost) {
        const label = pricing === 'local' ? 'Estimasi lokal · Harga GCP belum tersedia' :
          project ? 'Harga publik Google Cloud · ' + new Date(check.checked_at * 1000).toLocaleTimeString('id-ID') :
          'Simulasi tarif lokal · Harga GCP dan kuota tersedia di Cloud Shell';
        result.append(...costDetails(cost, label, pricing === 'local'), limitCost(cost, Number(limit.value)) ?? '',
          spot.checked ? el('small', {}, spotCost) : '');
      }
      if (!project) return result;
      const error = message => result.append(el('p', { class: 'inline-error' }, message));
      if (check.error) error(check.error);
      if (pricing === 'local') {
        result.append(el('p', {}, 'Anda bisa deploy GGUF di CPU tanpa mengaktifkan Cloud Billing API. Tagihan GCP bisa berbeda dari estimasi lokal.'));
      }
      if (check.price_error) {
        result.append(el('details', {},
          el('summary', {}, pricing === 'local' ? 'Detail pemeriksaan harga GCP' : 'Harga GCP belum tersedia'),
          el('small', {}, check.price_error)));
      }
      if (check.quota_error) error('Kuota GPU belum terverifikasi. ' + check.quota_error);
      if (current.gpu && check.quota) {
        result.append(quotaDetails(current.gpu, region.value, check.quota));
        if (check.quota.remaining < 1) error(quotaWarning(check.quota));
        else result.append(el('small', {}, 'Kuota cukup untuk 1 GPU. Kapasitas zona dapat berubah.'));
      }
      const actions = group(button('Periksa lagi', 'refresh', () => checkCloud(), 'small'));
      if (check.can_enable) actions.append(button('Aktifkan API harga dan kuota', 'plus', () => {
        actions.replaceChildren(
          el('p', {}, 'Aktifkan Cloud Billing API dan Compute Engine API untuk ' + project + '? Langkah ini tidak membuat VM.'),
          button('Ya, aktifkan API', 'check', () => checkCloud(true), 'small primary'),
          button('Batal', null, display, 'small'));
      }, 'small'));
      if (current.gpu) {
        const needed = check.quota?.remaining < 1;
        actions.append(button(needed ? 'Ajukan kenaikan kuota' : 'Status pengajuan', needed ? 'plus' : 'clock',
          () => gpuQuotaDialog({
            project, account, machine: current.machine, zone: zone.value, region: region.value, gpu: current.gpu,
            model: data.model || data.repo, task: tasks[data.task || 'chat'], vram: data.vram,
            signal: checking.signal, recheck: () => checkCloud()
          }), needed ? 'small primary' : 'small'));
      }
      result.append(actions);
      return result;
    }
    function renderSizing(fit) {
      const row = (name, value) => [el('dt', {}, name), el('dd', {}, value)];
      sizing.replaceChildren(el('summary', {}, 'Rincian hitungan'),
        el('dl', { class: 'facts' },
          row('Bobot model', num(data.weights, 2) + ' GiB'),
          row('Cache dan runtime', num(Math.max(0, fit.need - data.weights), 2) + ' GiB'),
          row('Kebutuhan ' + fit.unit, num(fit.need) + ' GiB'),
          row(fit.unit + ' mesin', num(fit.have) + ' GiB'),
          gpuFits(data).map(g => row(g.gpu + ' · ' + g.vram + ' GiB',
            el('span', { class: g.state === 'Cukup' ? 'success-text' : g.state === 'Kurang' ? 'inline-error' : 'muted' }, g.state)))),
        el('small', {}, 'Untuk beberapa sesi sekaligus, pakai Cek spek minimum di halaman LLM VM.'));
      return sizing;
    }
    function display() {
      if (!data || !current) return;
      const size = disk.valueAsNumber;
      const valid = disk.checkValidity();
      const pricing = project ? vmPricing(current, check, data.format) : 'preview';
      const cost = pricing ? vmCost(current, valid ? size : current.disk, pricing === 'gcp' ? check.rates : null) : null;
      consent.disabled = saving || !readyToDeploy(current, check, data.access, data.format);
      submit.disabled = !project || consent.disabled || !consent.checked || !valid;
      const gpu = current.gpu ? current.gpu + ' · ' + current.vram + ' GiB VRAM' : 'CPU';
      const runtime = modelRuntime(data);
      const fit = memoryFit(data, current);
      plan.replaceChildren(
        ...(original ? [group(el('small', {}, 'Model awal · ' + original.repo),
          button('Kembali ke pilihan GPU', null, restoreGpu, 'small'))] : []),
        el('div', { class: 'section-head' }, el('strong', {}, (current === recommend(data, mode.value, region.value) ? 'Rekomendasi' : 'Pilihan Anda') + ' · ' + gpu),
          el('span', { class: 'pill' }, runtime)),
        el('div', { class: 'spec-fit' + (fit.fits ? '' : ' short') }, icon(fit.fits ? 'check' : 'alert', 15),
          fit.unit + (fit.fits ? ' cukup · sisa ' : ' kurang ') + num(Math.abs(fit.spare)) + ' GiB'),
        el('p', {}, current.machine + ' · ' + current.cpu + ' vCPU · ' + current.ram + ' GiB RAM · ' + (valid ? size : current.disk) + ' GB disk'),
        el('p', {}, zone.value, ' · ', httpLink('https://huggingface.co/' + data.repo, data.repo)),
        el('p', {}, [tasks[data.task || 'chat'], data.architecture || data.pipeline].filter(Boolean).join(' · ')),
        el('p', {}, data.format + ' · Bobot total ≈ ' + data.weights.toFixed(2) + ' GiB · Kebutuhan ≈ ' +
          (current.gpu ? data.vram + ' GiB VRAM' : data.ram + ' GiB RAM') +
          (data.task === 'speech' ? ' · Dikte melalui mikrofon' : data.context ? ' · ' + num(data.context) + ' token' :
            ' · Satu masukan per permintaan')),
        ...(data.format === 'GGUF' ? [el('p', {}, data.file), el('small', {}, ggufChatInfo(data))] : []),
        renderSizing(fit),
        renderCheck(cost, pricing),
        ...(valid ? [] : [el('p', { class: 'inline-error' }, 'Pilih disk ' + current.disk + '–200 GB.')]));
    }
    function chooseMachine(preferred) {
      reset();
      current = data.options.find(c => c.machine === machine.value && inRegion(c, region.value));
      zone.replaceChildren(...current.zones.map(z => opt(z, z, z === preferred?.zone)));
      disk.min = current.disk;
      disk.value = preferred?.disk >= current.disk && preferred.disk <= 200 ? preferred.disk : current.disk;
      checkCloud();
    }
    function chooseRegion(preferred) {
      const available = choices(data, mode.value).filter(c => inRegion(c, region.value));
      const pick = available.find(c => c.machine === preferred?.machine) || recommend(data, mode.value, region.value);
      machine.replaceChildren(...available.map(c =>
        opt(c.machine, c.machine + ' · ' + (c.gpu || 'CPU') + ' · ' + c.ram + ' GiB RAM', c === pick)));
      chooseMachine(preferred);
    }
    function recommendRegion(previous) {
      reset();
      if (!data) return;
      const available = regions.filter(r => choices(data, mode.value).some(c => inRegion(c, r.id)));
      const preferred = recommend(data, mode.value);
      const selected = available.find(r => r.id === previous?.region) || available.find(r => inRegion(preferred, r.id));
      region.replaceChildren(...available.map(r => opt(r.id, r.name + ' · ' + r.id, r === selected)));
      chooseRegion(previous);
    }
    function lookup(delay, previous, resolved) {
      cancel();
      reset();
      consent.disabled = true;
      hub.hidden = true;
      hub.replaceChildren();
      data = current = null;
      advanced.hidden = true;
      region.replaceChildren();
      region.disabled = mode.disabled = context.disabled = true;
      const next = link.value.trim().replace(/\.gguf\?download=true$/, '.gguf') || preset.value;
      if (source !== next && !resolved) {
        original = null;
        wanted = 0;
      }
      source = next;
      plan.textContent = source ? 'Menghitung kebutuhan model…' : 'Tempel link model atau pilih model dari daftar.';
      if (!source) return;
      pending = setTimeout(async () => {
        const controller = request = new AbortController();
        try {
          const response = resolved || await api('/cloud/vm-plan', { method: 'POST', body: { model: source, context: wanted }, signal: controller.signal });
          if (controller.signal.aborted) return;
          data = response;
          renderHub();
          context.replaceChildren(...data.contexts.map(n => opt(n, num(n) + ' token', n === data.context)));
          contextField.hidden = !data.contexts.length;
          context.disabled = data.contexts.length < 2;
          for (const item of mode.options) item.disabled = !choices(data, item.value).length;
          if (mode.selectedOptions[0]?.disabled) mode.value = 'auto';
          region.disabled = mode.disabled = advanced.hidden = false;
          recommendRegion(previous);
        } catch (err) {
          if (controller.signal.aborted) return;
          context.disabled = context.options.length < 2;
          plan.replaceChildren(el('p', { class: 'inline-error' }, err.message),
            button('Coba lagi', 'refresh', () => lookup(0), 'small'));
        }
      }, delay);
    }
    link.oninput = () => { preset.value = ''; lookup(450); };
    link.onkeydown = e => { if (e.key === 'Enter') { e.preventDefault(); lookup(0); } };
    preset.onchange = () => { link.value = ''; lookup(0); if (!preset.value) link.focus(); };
    context.onchange = () => {
      wanted = Number(context.value);
      // Keep a machine the user picked, but size the recommendation again.
      const chosen = current && current !== recommend(data, mode.value, region.value);
      lookup(0, { region: region.value, zone: zone.value, machine: chosen && current.machine });
    };
    mode.onchange = () => recommendRegion({ region: region.value, zone: zone.value });
    region.onchange = () => chooseRegion();
    machine.onchange = () => chooseMachine();
    zone.onchange = () => checkCloud();
    disk.oninput = name.oninput = monitoring.onchange = limit.onchange = idle.onchange = () => { reset(); display(); };
    consent.onchange = display;
    lookup(0);
    form.onsubmit = async event => {
      event.preventDefault();
      if (!project || !current || submit.disabled || !form.reportValidity() || saving) return;
      const body = { project, name: name.value, model: source, revision: data.revision, task: data.task, zone: zone.value,
        cpu: current.cpu, machine: current.machine, disk: disk.valueAsNumber,
        monitoring: monitoring.checked, max_run: Number(limit.value), context: data.context,
        idle: Number(idle.value), spot: spot.checked, confirm: consent.checked };
      saving = true;
      const controls = [...form.elements].filter(c => !c.disabled);
      controls.forEach(c => { c.disabled = true; });
      submit.textContent = 'Memeriksa dan membuat VM…';
      try {
        const row = await api(route, { method: 'POST', body, signal });
        modal.close();
        render({ ...catalog, deployments: [row, ...catalog.deployments.filter(r => r.id !== row.id)] });
        rows.scrollIntoView({ block: 'nearest' });
        await refresh();
      } catch (err) {
        if (!signal.aborted) {
          notify(err.message, true);
          if (modal.open) {
            if (data.access) lookup(0);
            else checkCloud();
          }
        }
      }
      finally {
        saving = false;
        controls.forEach(c => { c.disabled = false; });
        submit.textContent = 'Buat VM dan deploy';
        reset();
      }
    };
  }
  refresh();
  return section;
}
