// Tells the user when a VM finishes its setup, also while another tab is open.
import { api, button, el, group, guarded, notify, store } from './ui.js';

const setup = ['creating', 'drivers', 'installing', 'authorizing', 'downloading', 'starting'];
const supported = () => 'Notification' in window && window.isSecureContext;
const enabled = () => supported() && Notification.permission === 'granted' && store.get('vm-alerts', false) === true;

// Remembers which VMs are being set up and returns those that just ended.
export function finished(waiting, rows) {
  const ended = [];
  const known = new Set(rows.map((row) => row.id));
  for (const id of waiting) if (!known.has(id)) waiting.delete(id);
  for (const row of rows) {
    if (setup.includes(row.status)) waiting.add(row.id);
    else if (waiting.has(row.id) && row.status !== 'checking') {
      waiting.delete(row.id);
      if (['ready', 'failed'].includes(row.status)) ended.push(row);
    }
  }
  return ended;
}

function show(title, body, tag) {
  // The same tag in two tabs shows one notification.
  const note = new Notification(title, { body, tag });
  note.onclick = () => {
    window.focus();
    note.close();
  };
  return note;
}

function tell(row) {
  const ready = row.status === 'ready';
  const title = 'VM ' + row.name + (ready ? ' siap dipakai' : ' gagal disiapkan');
  if (document.hidden && enabled()) {
    try {
      const note = show(title, ready ? 'Buka dashboard untuk memakainya.' : row.message, 'vm-' + row.id + row.status);
      note.addEventListener('click', () => { location.hash = row.task === 'native' ? '#native' : '#llm'; });
    } catch { /* The browser can withdraw support. The notice below stays. */ }
  }
  notify(title + '.', !ready);
}

// Returns a function that checks all VMs of this dashboard once.
export function vmWatcher() {
  const waiting = new Set();
  return async () => {
    const lists = await Promise.all(['/cloud/vms', '/cloud/native-vms'].map((route) => api(route)));
    finished(waiting, lists.flatMap((data) => data.deployments)).forEach(tell);
  };
}

async function enable() {
  if ((await Notification.requestPermission()) !== 'granted')
    throw new Error('Notifikasi diblokir. Izinkan notifikasi untuk situs ini di pengaturan browser.');
  try {
    show('Notifikasi aktif', 'Anda akan diberi tahu saat VM siap atau gagal.', 'vm-alerts');
  } catch {
    // Chrome on Android offers the API but refuses to use it from a page.
    throw new Error('Browser ini tidak mendukung notifikasi dari halaman web.');
  }
  store.set('vm-alerts', true);
}

export function alertsPanel() {
  const body = el('section', { class: 'panel' });
  const draw = () => {
    const on = enabled();
    body.replaceChildren(
      el('div', { class: 'settings-text' }, el('h2', {}, 'Notifikasi VM'), el('p', { class: 'muted' }, supported()
        ? 'Beri tahu saat VM siap atau gagal, walau Anda sedang membuka tab lain. Dashboard harus tetap terbuka di browser.'
        : 'Notifikasi memerlukan HTTPS atau localhost dan browser yang mendukungnya.')),
      supported()
        ? group(button(on ? 'Matikan notifikasi' : 'Aktifkan notifikasi', null, () => guarded(async () => {
            if (on) store.set('vm-alerts', false);
            else await enable();
            draw();
          }), ''))
        : '');
  };
  draw();
  return body;
}

// Shown beside a VM that is being set up, until the user turns notifications on or off.
export function alertsOffer() {
  if (!supported() || Notification.permission === 'denied' || store.get('vm-alerts', null) !== null) return null;
  const offer = button('Beri tahu saat siap', null, () => guarded(async () => {
    await enable();
    offer.remove();
  }), 'small');
  return offer;
}
