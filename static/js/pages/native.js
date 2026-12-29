import { api, el, group, guarded, button, field, opt, dialog, heading, notify, httpLink, chips, copyText, statusPill } from '../ui.js';
import { agentOption, costDetails, inRegion, labels, limitCost, limitField, limitSelect, logDialog, powerDialog, quotaDetails,
  readyToDeploy, spotCost, spotOption, stopLabel, vmCost, vmPricing } from './compute.js';
import { gpuQuotaDialog, quotaWarning } from './gpu-quota.js';

const route = '/cloud/native-vms';
const stages = {
  creating: 'Membuat VM', starting: 'Menyalakan VM', ready: 'Aktif', stopping: 'Mematikan VM',
  stopped: 'Mati', checking: 'Memeriksa VM', deleting: 'Menghapus VM', failed: 'Gagal'
};
const isBusy = row => !['ready', 'failed', 'stopped'].includes(row.status);

export const sshCommand = row => 'gcloud compute ssh ' + row.name + ' --project=' + row.project +
  ' --zone=' + row.zone + ' --tunnel-through-iap';

export function nativePage(view, ctx) {
  const { signal } = ctx;
  const info = el('p', { class: 'muted' }, 'Memeriksa akun Cloud Shell…');
  const error = el('p', { class: 'inline-error', role: 'alert' });
  const rows = el('div', { class: 'cloud-deployments' });
  const create = button('Buat VM', 'plus', () => createDialog(), 'primary');
  create.disabled = true;
  view.replaceChildren(
    heading('Native VM', 'Buat VM Compute Engine kosong tanpa model LLM. Anda bebas memasang aplikasi sendiri.'),
    el('section', { class: 'panel cloud-panel' },
      el('div', { class: 'section-head' }, el('div', {}, el('h2', {}, 'VM Anda'), info),
        group(button('Segarkan VM', 'refresh', () => refresh(), 'icon-only'), create)), error, rows));
  let catalog, timer, version = 0;
  signal.addEventListener('abort', () => clearTimeout(timer), { once: true });

  function render(data) {
    catalog = data;
    create.disabled = false;
    info.textContent = data.project ? data.project + ' · ' + data.account
      : 'Coba pilihan mesin dan estimasi biaya. Pembuatan VM hanya tersedia di Cloud Shell.';
    rows.replaceChildren(...(data.deployments.length ? data.deployments.map(card)
      : [el('p', { class: 'cloud-empty' }, 'Belum ada VM. Pilih Buat VM untuk memulai.')]));
  }
  async function refresh() {
    const ticket = ++version;
    clearTimeout(timer);
    try {
      const data = await api(route, { signal });
      if (signal.aborted || version !== ticket) return;
      error.textContent = '';
      render(data);
    } catch (err) {
      if (!signal.aborted && version === ticket) error.textContent = err.message;
    } finally {
      if (!signal.aborted && version === ticket)
        timer = setTimeout(refresh, catalog?.deployments.some(isBusy) ? 3000 : 30000);
    }
  }

  function card(row) {
    const actions = group();
    const control = (action, kind = '') => button(labels[action], null,
      () => powerDialog(row, action, { signal, done: refresh }), 'small ' + kind);
    if (row.status === 'ready') actions.append(button('Salin perintah SSH', 'copy',
      () => guarded(() => copyText(sshCommand(row), 'Perintah SSH disalin.')), 'small primary'));
    if (row.status !== 'deleting') {
      if (row.zones?.length) actions.append(control('move', 'primary'));
      if (row.status === 'failed') actions.append(control('retry'));
      if (row.status === 'stopped') actions.append(control('start'));
      else if (row.provisioned && row.status !== 'stopping') actions.append(control('stop'));
      if (row.provisioned && row.status !== 'stopped') actions.append(button('Lihat log', 'text', () => logDialog(row, signal), 'small'));
      actions.append(button(labels.delete, 'trash',
        () => powerDialog(row, 'delete', { signal, done: refresh }), 'small icon-only quiet danger'));
    }
    const image = catalog.images.find(i => i.id === row.image)?.name || row.image;
    const link = 'https://console.cloud.google.com/compute/instancesDetail/zones/' + encodeURIComponent(row.zone) +
      '/instances/' + encodeURIComponent(row.name) + '?project=' + encodeURIComponent(row.project);
    return el('article', { class: 'cloud-row' },
      el('div', { class: 'section-head' }, el('h3', {}, row.provisioned ? httpLink(link, row.name) : row.name),
        statusPill(row.status, stages[row.status])),
      chips(image, row.zone, row.machine, row.disk + ' GB', !!row.spot && 'Spot', row.monitoring && 'Ops Agent',
        row.status !== 'stopped' && stopLabel(row.started, row.max_run)),
      row.message ? el('p', { class: row.status === 'failed' ? 'inline-error' : 'muted' }, row.message) : null,
      row.status === 'ready' ? el('code', { class: 'vm-ssh' }, sshCommand(row)) : null,
      row.status === 'failed' && row.provisioned ? el('p', { class: 'muted' },
        'VM mungkin masih dikenai biaya. Periksa di Google Cloud Console, atau hapus jika selesai.') : null,
      actions);
  }

  function createDialog() {
    const { project, account, options, images, regions, disk: limits } = catalog;
    const name = el('input', { required: true, maxlength: 63, value: 'vm-' + Date.now().toString(36),
      pattern: '[a-z]([a-z0-9\\-]{0,61}[a-z0-9])?', autocapitalize: 'none', spellcheck: 'false' });
    const image = el('select', {}, images.map(i => opt(i.id, i.name, i.id === 'ubuntu-2404-lts-amd64')));
    const region = el('select', {}, regions.map(r => opt(r.id, r.name + ' · ' + r.id)));
    const machine = el('select'), zone = el('select');
    const disk = el('input', { type: 'number', min: limits.min, max: limits.max, step: 1, required: true });
    const plan = el('div', { class: 'vm-estimate', 'aria-live': 'polite' });
    const limit = limitSelect(0);
    const monitoring = el('input', { type: 'checkbox' });
    const spot = el('input', { type: 'checkbox', onchange: () => checkCloud() });
    const consent = el('input', { type: 'checkbox', required: true });
    const submit = el('button', { class: 'btn primary', type: 'submit', disabled: true }, 'Buat VM');
    const form = el('form', { class: 'stack vm-form' },
      el('p', { class: 'muted' }, project ? project + ' · ' + account
        : 'Pratinjau biaya. Pembuatan VM tersedia saat dashboard berjalan di Cloud Shell.'),
      el('div', { class: 'form-grid' }, field('Nama VM', name), field('Sistem operasi', image)),
      el('div', { class: 'form-grid' }, field('Region', region), field('Zona', zone)),
      el('div', { class: 'form-grid' }, field('Mesin', machine), field('Disk boot (GB)', disk)),
      plan, limitField(limit), spotOption(spot), agentOption(monitoring, 'Data GPU juga memerlukan driver NVIDIA, yang Anda pasang sendiri.'),
      project ? el('label', { class: 'check cloud-consent' }, consent,
        el('span', {}, 'Saya menyetujui biaya VM dan disk, aktivasi Compute Engine dan IAP serta aturan firewall SSH melalui IAP di jaringan default. Menutup dashboard tidak mematikan VM.')) : null,
      project ? group(submit) : null);
    const modal = dialog('Buat VM tanpa LLM', form);
    modal.classList.add('vm-dialog');
    let current, check, checking, saving = false;
    modal.addEventListener('close', () => checking?.abort(), { once: true });
    signal.addEventListener('abort', () => modal.close(), { once: true });

    function reset() {
      consent.checked = false;
      submit.disabled = true;
    }
    function pickRegion() {
      const available = options.filter(c => inRegion(c, region.value));
      const previous = machine.value || 'e2-medium';
      const choice = c => opt(c.machine, c.machine + ' · ' + c.cpu + ' vCPU · ' + c.ram + ' GiB' + (c.gpu ? ' · ' + c.gpu : ''),
        c.machine === previous);
      machine.replaceChildren(
        el('optgroup', { label: 'CPU' }, available.filter(c => !c.gpu).map(choice)),
        el('optgroup', { label: 'GPU NVIDIA' }, available.filter(c => c.gpu).map(choice)));
      if (!available.some(c => c.machine === previous)) machine.value = 'e2-medium';
      pickMachine();
    }
    function pickMachine() {
      const previous = current;
      current = options.find(c => c.machine === machine.value && inRegion(c, region.value));
      zone.replaceChildren(...current.zones.map(z => opt(z, z)));
      // Keep a size the user typed. Otherwise follow the suggestion for this machine.
      if (!previous || disk.valueAsNumber === previous.disk) disk.value = current.disk;
      checkCloud();
    }
    async function checkCloud(enable = false) {
      checking?.abort();
      check = null;
      reset();
      display();
      if (!project) return;
      const controller = checking = new AbortController();
      const send = (path, body) => api(path, { method: 'POST', body, signal: controller.signal });
      try {
        if (enable) await send('/cloud/vm-check/enable', { project, confirm: true });
        const result = await send('/cloud/vm-check', { project, machine: current.machine, zone: zone.value, spot: spot.checked });
        if (!controller.signal.aborted) check = result;
      } catch (err) {
        if (!controller.signal.aborted) check = { error: err.message };
      }
      if (!controller.signal.aborted) display();
    }
    function checkDetails() {
      const warn = message => el('p', { class: 'inline-error' }, message);
      const nodes = [];
      if (check.error) nodes.push(warn(check.error));
      if (check.price_error) nodes.push(el('details', {}, el('summary', {}, 'Harga GCP belum tersedia'),
        el('small', {}, check.price_error)));
      if (check.quota_error) nodes.push(warn('Kuota GPU belum terverifikasi. ' + check.quota_error));
      const lacking = current.gpu && check.quota?.remaining < 1;
      if (current.gpu && check.quota) {
        nodes.push(quotaDetails(current.gpu, region.value, check.quota));
        if (lacking) nodes.push(warn(quotaWarning(check.quota)));
      }
      const actions = group(button('Periksa lagi', 'refresh', () => checkCloud(), 'small'));
      if (check.can_enable) actions.append(button('Aktifkan API harga dan kuota', 'plus', () => {
        actions.replaceChildren(
          el('p', {}, 'Aktifkan Cloud Billing API dan Compute Engine API untuk ' + project + '? Langkah ini tidak membuat VM.'),
          button('Ya, aktifkan API', 'check', () => checkCloud(true), 'small primary'),
          button('Batal', null, display, 'small'));
      }, 'small'));
      if (current.gpu) actions.append(button(lacking ? 'Ajukan kenaikan kuota' : 'Status pengajuan', lacking ? 'plus' : 'clock',
        () => gpuQuotaDialog({ project, account, machine: current.machine, zone: zone.value, region: region.value,
          gpu: current.gpu, signal: checking.signal, recheck: () => checkCloud() }), lacking ? 'small primary' : 'small'));
      return [...nodes, actions];
    }
    function display() {
      const valid = disk.checkValidity();
      const pricing = project ? vmPricing(current, check, 'native') : 'preview';
      const cost = pricing && valid ? vmCost(current, disk.valueAsNumber, pricing === 'gcp' ? check.rates : null) : null;
      consent.disabled = saving || !readyToDeploy(current, check, null, 'native');
      submit.disabled = !project || consent.disabled || !consent.checked || !valid;
      const label = pricing === 'gcp' ? 'Harga publik Google Cloud · ' + new Date(check.checked_at * 1000).toLocaleTimeString('id-ID')
        : pricing === 'local' ? 'Estimasi lokal · Tagihan GCP bisa berbeda' : 'Simulasi tarif lokal';
      plan.replaceChildren(
        el('strong', {}, current.machine + (current.gpu ? ' · ' + current.gpu + ' · ' + current.vram + ' GiB VRAM' : '')),
        el('p', {}, current.cpu + ' vCPU' + (/^e2-(micro|small|medium)$/.test(current.machine) ? ' bersama' : '') + ' · ' + current.ram + ' GiB RAM · ' + zone.value),
        ...(current.gpu ? [el('small', {}, 'Driver NVIDIA tidak dipasang otomatis.')] : []),
        el('div', { class: 'vm-check' },
          ...(valid ? [] : [el('p', { class: 'inline-error' }, 'Pilih disk ' + limits.min + '–' + limits.max + ' GB.')]),
          ...(cost ? [...costDetails(cost, label, pricing === 'local'), limitCost(cost, Number(limit.value)),
            spot.checked ? el('small', {}, spotCost) : null].filter(Boolean) : []),
          ...(!project ? [] : check ? checkDetails()
            : [current.gpu ? 'Memeriksa harga dan kuota GPU di GCP…' : 'Mengambil harga dari GCP…'])));
    }
    region.onchange = pickRegion;
    machine.onchange = pickMachine;
    zone.onchange = () => checkCloud();
    disk.oninput = name.oninput = image.onchange = monitoring.onchange = limit.onchange = () => { reset(); display(); };
    consent.onchange = display;
    form.onsubmit = async event => {
      event.preventDefault();
      if (!project || submit.disabled || saving || !form.reportValidity()) return;
      const body = { project, name: name.value, zone: zone.value, machine: current.machine,
        disk: disk.valueAsNumber, image: image.value, monitoring: monitoring.checked,
        max_run: Number(limit.value), spot: spot.checked, confirm: consent.checked };
      saving = true;
      const controls = [...form.elements].filter(c => !c.disabled);
      controls.forEach(c => { c.disabled = true; });
      submit.textContent = 'Membuat…';
      try {
        await api(route, { method: 'POST', body, signal });
        modal.close();
        await refresh();
      } catch (err) {
        if (!signal.aborted) notify(err.message, true);
      } finally {
        saving = false;
        controls.forEach(c => { c.disabled = false; });
        submit.textContent = 'Buat VM';
        reset();
        if (modal.open) checkCloud();
      }
    };
    pickRegion();
  }
  return refresh();
}
