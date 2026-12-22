import { api, button, el, gauge, group, guarded, heading, httpLink, icon, num, statusPill } from '../ui.js';
import { newest, rate, timeChart } from '../chart.js';
import { statuses } from './instances.js';

const ranges = [[1, '1 jam'], [6, '6 jam'], [24, '24 jam'], [168, '7 hari']];
const percent = (value) => num(value, 0) + '%';
const AGENT = 'https://docs.cloud.google.com/monitoring/agent/ops-agent/installation';

export function monitorPage(view, ctx) {
  const { signal, target } = ctx;
  const { project, zone, name } = target;
  const query = '?project=' + encodeURIComponent(project) + '&zone=' + encodeURIComponent(zone) +
    '&name=' + encodeURIComponent(name);
  let hours = 1, version = 0, charts = [], shown = '';
  const state = el('span');
  const refresh = button('Segarkan', 'refresh', () => load());
  const tabs = el('div', { class: 'segments', role: 'group', 'aria-label': 'Rentang waktu' });
  const updated = el('p', { class: 'muted' }, 'Memuat data VM…');
  const message = el('div', { class: 'stack', 'aria-live': 'polite' });
  const gauges = el('section', { class: 'gauges', 'aria-label': 'Pemakaian terakhir' });
  const plots = el('div', { class: 'plots' });
  const about = el('div', { class: 'plots' });
  const head = heading(name, project + ' · ' + zone,
    httpLink('https://console.cloud.google.com/compute/instancesDetail/zones/' + encodeURIComponent(zone) +
      '/instances/' + encodeURIComponent(name) + '?project=' + encodeURIComponent(project), 'Buka di Google Cloud'), refresh);
  head.querySelector('.actions a').className = 'btn';
  head.querySelector('h1').after(state);
  view.replaceChildren(
    el('a', { class: 'back-link', href: '#instances' }, icon('chevron', 16), 'Daftar VM'),
    head, el('div', { class: 'section-head' }, tabs, updated), message, gauges, plots, about);

  function drawTabs() {
    tabs.replaceChildren(...ranges.map(([value, label]) => {
      const tab = button(label, null, () => {
        hours = value;
        drawTabs();
        tabs.querySelector('[aria-pressed="true"]').focus();
        load();
      });
      tab.setAttribute('aria-pressed', String(hours === value));
      return tab;
    }));
  }

  function drawError(data) {
    if (!data.error) return message.replaceChildren();
    const actions = group();
    if (data.can_enable) actions.append(button('Aktifkan Cloud Monitoring API', 'plus', () => {
      const yes = button('Ya, aktifkan API', 'check', () => guarded(async () => {
        yes.disabled = true;
        try {
          await api('/cloud/monitoring/enable', { method: 'POST', body: { project, confirm: true }, signal });
          await load();
        } finally {
          yes.disabled = false;
        }
      }), 'primary');
      actions.replaceChildren(el('p', {}, 'Aktifkan Cloud Monitoring API untuk ' + project + '? VM Anda tidak berubah.'),
        yes, button('Batal', null, () => drawError(data)));
    }));
    message.replaceChildren(el('section', { class: 'panel' },
      el('h2', {}, data.disabled ? 'Cloud Monitoring belum aktif'
        : data.series ? 'Sebagian grafik belum dapat dimuat' : 'Grafik belum dapat dimuat'),
      el('p', { class: data.disabled ? 'muted' : 'inline-error' }, data.disabled
        ? 'Grafik pemakaian memerlukan Cloud Monitoring API di project ini.' +
          (data.can_enable ? '' : ' Aktifkan API itu di Google Cloud Console, lalu segarkan.')
        : data.error), actions));
  }

  function drawAbout(vm, series, failed) {
    const date = (value) => value ? new Date(value).toLocaleString('id-ID', { dateStyle: 'medium', timeStyle: 'short' }) : null;
    const facts = [
      ['Tipe mesin', vm.machine], ['vCPU', vm.cpus], ['Memori', vm.memory_mb ? num(vm.memory_mb / 1024) + ' GiB' : null],
      ['Disk', vm.disk_gb ? vm.disk_gb + ' GB' : null], ['GPU', vm.gpus.join(', ')],
      ['IP publik', vm.external_ip], ['IP internal', vm.internal_ip],
      ['Terakhir dinyalakan', date(vm.started)], ['Dibuat', date(vm.created)]
    ].filter(([, value]) => value);
    const missing = series?.cpu.length ? [
      series.memory.length || failed('memory') ? null : 'memori',
      series.disk.length || failed('disk') ? null : 'ruang disk',
      !vm.gpus.length || series.gpu.length || failed('gpu') ? null : 'GPU'].filter(Boolean) : [];
    about.replaceChildren(
      el('section', { class: 'panel' }, el('h2', {}, 'Detail VM'),
        el('dl', { class: 'facts' }, facts.flatMap(([label, value]) => [el('dt', {}, label), el('dd', {}, String(value))]))),
      ...(missing.length ? [el('section', { class: 'panel' }, el('h2', {}, 'Data yang belum tersedia'),
        el('p', {}, 'Belum ada data ' + new Intl.ListFormat('id-ID').format(missing) + ' pada rentang ini.'),
        el('p', { class: 'muted' }, vm.agent
          ? 'VM ini dibuat dengan opsi Ops Agent. Pemasangan berjalan setelah VM menyala dan datanya muncul beberapa menit kemudian. ' +
            'Data GPU juga memerlukan driver NVIDIA.'
          : 'Google hanya mencatat memori secara bawaan untuk mesin E2. Mesin lain, ruang disk, dan GPU memerlukan Ops Agent. ' +
            'Untuk VM baru, centang Pasang Ops Agent di form pembuatan VM. VM yang sudah ada perlu service account dengan ' +
            'peran Monitoring Metric Writer sebelum agent dipasang.'),
        el('p', {}, httpLink(AGENT, 'Cara memasang Ops Agent')))] : []));
  }

  function draw(data) {
    const { vm, end, step } = data;
    const failed = (key) => data.failed?.some((name) => key === 'memory' ? name.includes('memory') : name === key);
    // Google sends times as text.
    const series = data.series && Object.fromEntries(Object.entries(data.series).map(([key, points]) =>
      [key, points.map(([time, value]) => [Date.parse(time) / 1000, value])]));
    state.replaceChildren(statusPill(vm.status, statuses[vm.status]));
    updated.textContent = 'Diperbarui ' + new Date().toLocaleTimeString('id-ID', { hour: '2-digit', minute: '2-digit' }) +
      ' · Data Google terlambat beberapa menit';
    drawError(data);
    drawAbout(vm, series, failed);
    gauges.hidden = plots.hidden = !series;
    if (!series) return;
    const running = vm.status === 'RUNNING';
    const now = (key) => running ? newest(series[key], end, step) : null;
    const note = (key, detail, needsAgent) => !running ? 'VM tidak aktif' : now(key) != null ? detail
      : failed(key) ? 'Gagal dimuat'
      : needsAgent ? (vm.agent ? 'Menunggu Ops Agent' : 'Perlu Ops Agent') : 'Belum ada data';
    const e2 = vm.machine.startsWith('e2-');
    gauges.replaceChildren(
      gauge('CPU', now('cpu'), note('cpu', vm.cpus ? vm.cpus + ' vCPU' : 'Terakhir')),
      gauge('Memori', now('memory'), note('memory', vm.memory_mb ? 'dari ' + num(vm.memory_mb / 1024) + ' GiB' : 'Terakhir', !e2)),
      gauge('Ruang disk', now('disk'), note('disk', 'Partisi paling penuh', true)),
      ...(vm.gpus.length ? [gauge('GPU', now('gpu'), note('gpu', vm.gpus.join(', '), true))] : []));
    // Rebuild only when a chart appears or disappears, so an open table stays open.
    const wanted = [
      ['CPU', [{ key: 'cpu', label: 'CPU' }], percent, 100],
      ['Memori', [{ key: 'memory', label: 'Memori' }], percent, 100],
      ['Jaringan', [{ key: 'received', label: 'Masuk' }, { key: 'sent', label: 'Keluar' }], rate],
      ['Aktivitas disk', [{ key: 'disk_read', label: 'Baca' }, { key: 'disk_write', label: 'Tulis' }], rate],
      ['Ruang disk', [{ key: 'disk', label: 'Terpakai' }], percent, 100],
      ['GPU', [{ key: 'gpu', label: 'GPU' }], percent, 100]
    ].filter(([, lines]) => lines.some((line) => series[line.key].length));
    const names = wanted.map(([title]) => title).join();
    if (names !== shown || !charts.length) {
      shown = names;
      charts = wanted.map(([title, lines, format, max]) => timeChart(title, lines, { format, max, signal }));
      plots.replaceChildren(...(charts.length ? charts.map((chart) => chart.node)
        : [el('section', { class: 'panel' }, el('p', { class: 'empty' }, running
          ? 'Belum ada data pada rentang ini. VM baru biasanya perlu beberapa menit.'
          : 'VM tidak aktif pada rentang ini. Pilih rentang yang lebih panjang untuk melihat riwayatnya.'))]));
    }
    for (const chart of charts) chart.show({ start: data.start, end, step, series });
  }

  async function load(quiet = false) {
    const ticket = ++version;
    refresh.disabled = !quiet;
    try {
      const data = await api('/cloud/instances/metrics' + query + '&hours=' + hours, { signal });
      if (signal.aborted || ticket !== version) return;
      draw(data);
    } catch (err) {
      if (signal.aborted || ticket !== version) return;
      updated.textContent = 'Data belum diperbarui.';
      if (!quiet) message.replaceChildren(el('section', { class: 'panel' },
        el('p', { class: 'inline-error', role: 'alert' }, 'VM belum dapat dipantau. ' + err.message)));
    } finally {
      if (ticket === version) refresh.disabled = false;
    }
  }
  drawTabs();
  const timer = setInterval(() => { if (!document.hidden && !refresh.disabled) load(true); }, 60000);
  signal.addEventListener('abort', () => clearInterval(timer), { once: true });
  return load();
}
