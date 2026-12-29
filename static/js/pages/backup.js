import { api, request, el, button, field, group, dialog, download, guarded, notify, num } from '../ui.js';

const MIN = 12;
// The server refuses larger uploads and never creates a larger backup.
const LIMIT = 255 * 1024 * 1024;
const today = () => {
  const now = new Date();
  return [now.getFullYear(), now.getMonth() + 1, now.getDate()].map((n) => String(n).padStart(2, '0')).join('-');
};
const secret = (autocomplete) =>
  el('input', { type: 'password', autocomplete, required: true, minlength: MIN });
// The body is one line of JSON with the password, followed by the file.
export const restoreBody = (password, file) => new Blob([JSON.stringify({ password }) + '\n', file]);
export function restoreSummary(result) {
  const added = [
    [result.conversations, 'percakapan'],
    [result.providers, 'provider'],
    [result.vms, 'VM'],
    [result.services, 'layanan Cloud Run']
  ].filter(([count]) => count);
  return [
    added.length
      ? 'Dipulihkan: ' + added.map(([count, name]) => num(count, 0) + ' ' + name).join(', ') + '.'
      : 'Tidak ada data baru di cadangan ini.',
    result.kept ? num(result.kept, 0) + ' data sudah ada dan tidak diubah.' : '',
    result.invalid ? num(result.invalid, 0) + ' data dilewati karena tidak cocok dengan dashboard ini.' : ''
  ].filter(Boolean).join(' ');
}

function form(submit, action, ...fields) {
  return el('form', {
    class: 'stack',
    onsubmit: (event) => {
      event.preventDefault();
      guarded(async () => {
        submit.disabled = true;
        try {
          await action();
        } finally {
          submit.disabled = false;
        }
      });
    }
  }, ...fields.filter(Boolean), submit);
}

async function save() {
  const { enabled } = await api('/auth/status');
  const login = enabled ? el('input', { type: 'password', autocomplete: 'current-password', required: true }) : null;
  const password = secret('new-password');
  const repeat = secret('new-password');
  const submit = el('button', { type: 'submit', class: 'btn primary' }, 'Unduh cadangan');
  const modal = dialog('Cadangkan data', form(submit, async () => {
    if (password.value !== repeat.value) throw new Error('Kedua password belum sama.');
    const file = await (await request('/backup', { method: 'POST', body: { password: password.value, login_password: login?.value } })).blob();
    download('lmv-cadangan-' + today() + '.lmv', file, 'application/octet-stream');
    modal.close();
    notify('Cadangan diunduh. Simpan password-nya di tempat terpisah.');
  },
  login && field('Password dashboard', login, 'Cadangan berisi semua API key, jadi password login diminta lagi.'),
  field('Password cadangan', password, 'Minimal ' + MIN + ' karakter, boleh berbeda dari password dashboard. Tanpa password ini, cadangan tidak bisa dibuka lagi.'),
  field('Ulangi password', repeat)));
}

function restore(restored) {
  const file = el('input', { type: 'file', accept: '.lmv', required: true });
  const password = secret('off');
  const submit = el('button', { type: 'submit', class: 'btn primary' }, 'Pulihkan');
  const modal = dialog('Pulihkan data', form(submit, async () => {
    if (file.files[0].size > LIMIT) throw new Error('File ini lebih dari 256 MB dan bukan cadangan dari dashboard.');
    const body = restoreBody(password.value, file.files[0]);
    const result = await (await request('/backup/restore', { method: 'POST', body })).json();
    modal.close();
    restored(restoreSummary(result));
  },
  field('File cadangan', file, 'Data yang sudah ada di dashboard ini tidak ditimpa atau dihapus.'),
  field('Password cadangan', password)));
}

export function backupPanel() {
  const outcome = el('p', { role: 'status', hidden: true });
  return el('section', { class: 'panel' },
    el('div', { class: 'settings-text' },
      el('h2', {}, 'Cadangan data'),
      el('p', { class: 'muted' }, 'Simpan riwayat chat, provider beserta API key, dan catatan VM ke satu file terenkripsi. Isi disk VM dan login Google tidak ikut.')),
    group(
      button('Cadangkan data', 'export', () => guarded(save)),
      button('Pulihkan dari file', 'folder', () => restore((summary) => {
        outcome.textContent = summary;
        outcome.hidden = false;
      }))
    ),
    outcome);
}
