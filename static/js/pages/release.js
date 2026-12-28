import { api, el, copyText, button, group, guarded, httpLink } from '../ui.js';

const repo = 'https://github.com/mdaninas/infrastructure-dashboard-setter';
const command = 'python3 ~/cloudshell.py --update';

export function releaseText({ current, latest, update }) {
  if (!current) return 'Versi pengembangan. Pemeriksaan rilis baru hanya ada di versi rilis.';
  if (update) return 'Terpasang ' + current + '. Versi baru ' + latest + ' sudah tersedia.';
  return 'Terpasang ' + current + (latest ? '. Ini versi terbaru.' : '. Rilis terbaru belum bisa diperiksa.');
}

export function releasePanel(signal) {
  const text = el('p', { class: 'muted', role: 'status' }, 'Memeriksa versi…');
  const details = el('div', { class: 'stack', hidden: true });
  api('/version', { signal }).then((info) => {
    text.textContent = releaseText(info);
    if (!info.update) return;
    details.hidden = false;
    const notes = httpLink(repo + '/releases/tag/' + info.latest, 'Lihat rilis');
    details.replaceChildren(...(info.cloud_shell
      ? [el('p', {}, 'Hentikan dashboard di Cloud Shell dengan Ctrl+C, lalu jalankan:'),
        el('code', { class: 'vm-ssh' }, command),
        group(button('Salin perintah', 'copy', () => guarded(() => copyText(command, 'Perintah disalin.')), 'small'), notes)]
      : [group(httpLink(repo + '/blob/main/docs/host-on-vm.md', 'Cara memperbarui'), notes)]));
  }).catch((err) => {
    if (!signal.aborted) text.textContent = err.message;
  });
  return el('section', { class: 'panel' },
    el('div', { class: 'settings-text' }, el('h2', {}, 'Versi'), text), details);
}
