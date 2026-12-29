import { api, button, el, group, heading, icon, opt, statusPill, store, table } from '../ui.js';
import { runningCost, stopLabel } from './compute.js';

export const statuses = {
  RUNNING: 'Aktif', TERMINATED: 'Mati', STOPPING: 'Mematikan',
  STAGING: 'Menyiapkan', PROVISIONING: 'Membuat', SUSPENDED: 'Ditangguhkan',
  SUSPENDING: 'Menangguhkan', REPAIRING: 'Memperbaiki'
};

const kind = vm => vm.status === 'RUNNING' ? 'live'
  : ['TERMINATED', 'SUSPENDED'].includes(vm.status) ? 'off' : 'busy';

export function instancesPage(view, ctx) {
  const { signal } = ctx;
  const project = el('input', { placeholder: 'Project ID', 'aria-label': 'Project ID',
    maxlength: 30, spellcheck: 'false', autocapitalize: 'none', required: true,
    pattern: '[a-z][a-z0-9\\-]{4,28}[a-z0-9]', list: 'vm-projects' });
  const options = el('datalist', { id: 'vm-projects' });
  const submit = el('button', { class: 'btn', type: 'submit' }, 'Tampilkan VM');
  const picker = el('form', { class: 'actions', hidden: true }, project, options, submit);
  const title = el('p', { class: 'muted' });
  const rows = el('div', { class: 'stack', 'aria-live': 'polite' });
  const refresh = button('Segarkan', 'refresh', () => load(current));
  const search = el('input', { type: 'search', placeholder: 'Cari nama, mesin, atau zona',
    'aria-label': 'Cari VM' });
  const tabs = el('div', { class: 'segments', role: 'group', 'aria-label': 'Status VM' });
  const tools = el('div', { class: 'section-head', hidden: true },
    el('div', {}, el('h2', {}, 'Semua VM'), title),
    el('div', { class: 'actions inventory-tools' }, tabs, search));
  const connect = el('a', { class: 'btn', href: '#llm' }, icon('provider'), 'Koneksi Google Cloud');
  const overview = el('section', { class: 'panel fleet', 'aria-label': 'Ringkasan VM' });
  // Deployments created here, by page. Undefined until loaded.
  const owned = {};
  let machines = [];
  function drawOverview() {
    const tally = key => list.filter(vm => kind(vm) === key).length;
    const fact = (page, label) => el('div', {},
      el('dt', {}, el('a', { href: '#' + page }, label)),
      el('dd', {}, owned[page] ? owned[page].filter(row => row.status === 'ready').length + ' / ' + owned[page].length : '—',
        el('small', {}, page === 'llm' ? 'siap' : 'aktif')));
    const prices = list.map(vm => runningCost(vm, machines));
    const priced = prices.filter(n => n != null);
    const unknown = prices.length - priced.length;
    // Running first, so the strip reads as a proportion.
    const order = ['live', 'busy', 'off'];
    const blocks = list.toSorted((a, b) => order.indexOf(kind(a)) - order.indexOf(kind(b)));
    overview.replaceChildren(
      el('div', { class: 'fleet-top' },
        el('p', { class: 'fleet-count' }, el('strong', {}, loaded ? tally('live') : '—'),
          loaded ? 'dari ' + list.length + ' VM aktif' : 'VM aktif'),
        el('dl', { class: 'fleet-facts' },
          fact('native', 'Native VM'), fact('llm', 'LLM VM'),
          el('div', {}, el('dt', {}, 'Perkiraan biaya'),
            el('dd', { title: 'Perkiraan dari tarif lokal, termasuk disk VM yang mati. Belum termasuk transfer data dan pajak.' },
              priced.length ? 'US$' + priced.reduce((a, b) => a + b, 0).toFixed(3) : loaded && !list.length ? 'US$0' : '—',
              el('small', {}, '/jam' + (priced.length && unknown ? ' · ' + unknown + ' VM belum dihitung' : '')))))),
      el('div', { class: 'fleet-strip', role: 'img', 'aria-label': loaded
        ? tally('live') + ' aktif, ' + tally('busy') + ' dalam proses, ' + tally('off') + ' mati' : 'Memuat daftar VM' },
        blocks.length ? blocks.map(vm => el('span', { class: kind(vm), title: vm.name + ' · ' + (statuses[vm.status] || vm.status) }))
          : el('span')));
  }
  let list = [], current = '', filter = '', loaded = false;
  drawOverview();
  view.replaceChildren(
    heading('Daftar VM', 'Semua VM di project Anda, termasuk Native VM dan LLM VM. Pilih nama VM untuk memantaunya.', refresh),
    overview,
    el('section', { class: 'panel' }, picker, tools, rows));
  function type(vm) {
    for (const [page, label] of [['native', 'Native VM'], ['llm', 'LLM VM']]) {
      if (owned[page]?.some(row => row.name === vm.name && row.zone === vm.zone && row.project === current))
        return el('a', { href: '#' + page }, label);
    }
    return owned.native && owned.llm ? 'Lainnya' : '—';
  }
  async function loadOwned() {
    await Promise.all([['native', '/cloud/native-vms'], ['llm', '/cloud/vms']].map(async ([page, route]) => {
      try {
        const data = await api(route, { signal });
        owned[page] = data.deployments;
        if (page === 'native') machines = data.options;
      } catch { /* The page for that type shows the error. */ }
    }));
  }
  function price(vm) {
    const cost = runningCost(vm, machines);
    return cost == null ? '—' : el('span', { title: 'Perkiraan dari tarif lokal. Tagihan Google bisa berbeda.' },
      'US$' + cost.toFixed(3) + '/jam', kind(vm) === 'off' ? el('small', { class: 'option-note' }, 'Disk saja') : null);
  }
  function draw() {
    const term = search.value.trim().toLowerCase();
    const shown = list.filter(vm => [vm.name, vm.machine, vm.zone].join(' ').toLowerCase().includes(term)
      && (!filter || kind(vm) === filter));
    title.textContent = current;
    tabs.replaceChildren(...[['', 'Semua'], ['live', 'Aktif'], ['busy', 'Proses'], ['off', 'Mati']].map(([key, label]) => {
      const tab = button(label, null, () => {
        filter = key;
        draw();
        tabs.querySelector('[aria-pressed="true"]').focus();
      });
      const total = key ? list.filter(vm => kind(vm) === key).length : list.length;
      // The label and the count together are the name.
      tab.removeAttribute('aria-label');
      tab.append(' ', el('small', {}, String(total)));
      tab.setAttribute('aria-pressed', String(filter === key));
      return tab;
    }));
    rows.replaceChildren(table(['Nama VM', 'Status', 'Jenis', 'Tipe mesin', 'Biaya', 'Zona', 'Dibuat'], shown.map(vm => [
      el('a', { href: '#monitor/' + [current, vm.zone, vm.name].map(encodeURIComponent).join('/'),
        title: 'Pantau ' + vm.name }, vm.name),
      el('div', {}, statusPill(vm.status, statuses[vm.status]), kind(vm) !== 'off' && stopLabel(vm.started, vm.max_run, vm.deletes)
        ? el('small', { class: 'option-note' }, stopLabel(vm.started, vm.max_run, vm.deletes)) : null),
      type(vm), vm.machine, price(vm), vm.zone,
      vm.created ? new Date(vm.created).toLocaleDateString('id-ID', { dateStyle: 'medium' }) : '—'
    ]), list.length ? 'Tidak ada VM yang cocok dengan filter.' : 'Belum ada VM di project ini.', true));
  }
  // Background check. Redraws only on a change, so focus and scroll stay put.
  async function poll() {
    if (document.hidden || refresh.disabled || !loaded) return;
    try {
      const before = JSON.stringify([list, owned]);
      const project = current;
      const [data] = await Promise.all([
        api('/cloud/instances?project=' + encodeURIComponent(project), { signal }), loadOwned()]);
      if (signal.aborted || refresh.disabled || data.project !== project) return;
      list = data.instances;
      if (JSON.stringify([list, owned]) === before) return;
      drawOverview();
      draw();
    } catch { /* Keep the last list; Segarkan reports errors. */ }
  }
  async function load(id) {
    refresh.disabled = submit.disabled = project.disabled = true;
    tools.hidden = true;
    rows.replaceChildren(el('p', { class: 'muted' }, 'Memuat daftar VM…'));
    try {
      const fetchList = id => api('/cloud/instances' + (id ? '?project=' + encodeURIComponent(id) : ''), { signal });
      let [data] = await Promise.all([fetchList(id), loadOwned()]);
      if (data.source === 'select') {
        const { projects } = await api('/cloud/projects', { signal });
        options.replaceChildren(...projects.map(p => opt(p.id, p.name)));
        if (projects.length !== 1) {
          picker.hidden = false;
          rows.replaceChildren(el('p', {}, 'Pilih project atau masukkan Project ID untuk melihat VM.'));
          return;
        }
        data = await fetchList(projects[0].id);
      }
      if (signal.aborted) return;
      picker.hidden = data.source === 'shell';
      if (current !== data.project) search.value = filter = '';
      current = project.value = data.project;
      if (data.source === 'compute') store.set('vm-project', current);
      list = data.instances;
      loaded = true;
      drawOverview();
      tools.hidden = false;
      draw();
    } catch (err) {
      if (signal.aborted) return;
      picker.hidden = false;
      rows.replaceChildren(el('p', { class: 'inline-error', role: 'alert' },
        'Daftar VM belum dapat dimuat. ' + err.message), group(connect));
    } finally {
      refresh.disabled = submit.disabled = project.disabled = false;
    }
  }
  picker.onsubmit = event => { event.preventDefault(); load(project.value.trim()); };
  search.oninput = draw;
  const timer = setInterval(poll, 15000);
  signal.addEventListener('abort', () => clearInterval(timer), { once: true });
  return load(store.get('vm-project', '') || store.get('cloud-project', ''));
}
