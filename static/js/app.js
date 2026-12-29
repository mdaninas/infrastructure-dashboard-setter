import {
  api,
  el,
  icon,
  button,
  heading,
  panel,
  group,
  field,
  guarded,
  store,
  idPath
} from './ui.js';
import { chatPage, clearChatDrafts, discardChatDraft } from './pages/chat.js';
import { llmPage, providerPage, serverPage } from './pages/admin.js';
import { instancesPage } from './pages/instances.js';
import { monitorPage } from './pages/monitor.js';
import { nativePage } from './pages/native.js';
import { backupPanel } from './pages/backup.js';
import { releasePanel } from './pages/release.js';
import { orb } from './orb.js';
import { alertsPanel, vmWatcher } from './alerts.js';

const root = document.querySelector('#app');
const nav = [
  ['instances', 'Daftar VM', 'table', 'Daftar VM'],
  ['native', 'Native VM', 'cube', 'Native VM'],
  ['llm', 'LLM VM', 'chat', 'LLM VM'],
  ['chat', 'Chat', 'chat'],
  ['providers', 'Provider', 'provider', 'Provider'],
  ['server', 'Server', 'server', 'Server'],
  ['settings', 'Pengaturan', 'settings'],
  ['monitor', 'Monitoring VM', 'metrics']
];
let auth = {},
  activeRoute,
  generation = 0,
  historyVersion = 0,
  vmTimer,
  watchTimer,
  serverLink,
  themeControl;
let historyHost,
  historyRows = [],
  found = null, // Matches in message text for the current search, or null.
  searchTimer,
  historySearch,
  searchButton,
  providerCount,
  main,
  banner,
  mobileNav,
  menuButton;
const systemTheme = matchMedia('(prefers-color-scheme: dark)');
const narrowScreen = matchMedia('(max-width: 800px)');
function preferredTheme() {
  const mode = store.get('theme', 'system');
  return ['system', 'light', 'dark'].includes(mode) ? mode : 'system';
}
function theme(mode = preferredTheme()) {
  const dark = mode === 'dark' || (mode === 'system' && systemTheme.matches);
  document.documentElement.dataset.theme = dark ? 'dark' : 'light';
  if (themeControl) {
    const action = dark ? 'Gunakan tema terang' : 'Gunakan tema gelap';
    themeControl.replaceChildren(icon(dark ? 'sun' : 'moon', 17));
    themeControl.title = action;
    themeControl.setAttribute('aria-label', action);
  }
  document.querySelector('meta[name="theme-color"]').content = dark ? '#0e1013' : '#eef0f3';
}
function changeTheme(mode) {
  store.set('theme', mode);
  theme(mode);
}
theme();
systemTheme.addEventListener('change', () => theme());
const current = () => {
  const [page, id, child, conversation] = location.hash.slice(1).split('/');
  if (page === 'instances' && id && ['chat','transcribe'].includes(child)) {
    return { page: 'chat', speech: child === 'transcribe', vm: decodeURIComponent(id), id: conversation ? decodeURIComponent(conversation) : '' };
  }
  if (page === 'monitor' && conversation) {
    return { page, id: '', target: { project: id, zone: child, name: conversation } };
  }
  // The estimator moved into LLM VM. Old #specs links open it there.
  if (page === 'specs') return { page: 'llm', id: 'specs' };
  return {
    page: page !== 'monitor' && nav.some(([key]) => key === page) ? page : 'instances',
    id: id ? decodeURIComponent(id) : ''
  };
};
const chatRoot = vm => vm ? '#instances/' + idPath(vm) + '/chat' : '#chat';
const scopeQuery = vm => vm ? '?vm=' + idPath(vm) : '';
function setDrawer(open) {
  if (!mobileNav?.isConnected) return;
  const visible = open && narrowScreen.matches;
  mobileNav.classList.toggle('open', visible);
  mobileNav.inert = narrowScreen.matches && !visible;
  menuButton.setAttribute('aria-expanded', String(visible));
  if (visible) {
    mobileNav.setAttribute('role', 'dialog');
    mobileNav.setAttribute('aria-modal', 'true');
    mobileNav.setAttribute('aria-label', 'Riwayat chat');
  } else {
    mobileNav.removeAttribute('role');
    mobileNav.removeAttribute('aria-modal');
    mobileNav.removeAttribute('aria-label');
  }
  for (const node of document.querySelectorAll('.appbar, .mainnav, #workspace')) node.inert = visible;
  document.body.classList.toggle('drawer-open', visible);
}
function closeNav() {
  if (!mobileNav?.classList.contains('open')) return;
  setDrawer(false);
  menuButton.focus({ preventScroll: true });
}
function openNav() {
  setDrawer(true);
  mobileNav.querySelector('.history-close').focus();
}
narrowScreen.addEventListener('change', () => setDrawer(false));
function newChat() {
  closeNav();
  const { vm } = current();
  discardChatDraft(vm ? 'vm/' + vm + '/' : '');
  if (location.hash === chatRoot(vm)) {
    navigate();
  } else {
    location.hash = chatRoot(vm);
  }
}
function brand() {
  return el(
    'a',
    { class: 'brand', href: '#instances', 'aria-label': 'LMV' },
    el('span', { class: 'brand-mark' }, icon('brand', 21)),
    el('span', {}, 'LMV')
  );
}
function paintHistory() {
  if (!historyHost) return;
  const { id, page, vm } = current();
  const query = historySearch.hidden ? '' : historySearch.value.trim().toLocaleLowerCase('id');
  const text = query && found?.query === query ? found.rows : [];
  const excerpts = new Map(text.map((c) => [c.id, c.excerpt]));
  const rows = historyRows.filter((c) =>
    excerpts.has(c.id) || (c.title || 'Percakapan').toLocaleLowerCase('id').includes(query)
  );
  historyHost.replaceChildren(
    ...(rows.length
      ? rows.map((c) =>
          el(
            'a',
            {
              href: chatRoot(vm) + '/' + idPath(c.id),
              class: 'history-link' + (page === 'chat' && c.id === id ? ' selected' : ''),
              'aria-current': page === 'chat' && c.id === id ? 'page' : null,
              title: c.title
            },
            c.pinned ? el('span', { class: 'history-pin', role: 'img', 'aria-label': 'Disematkan' }, icon('pin', 13)) : null,
            el('span', { class: 'history-name' }, c.title || 'Percakapan',
              excerpts.get(c.id) ? el('small', {}, excerpts.get(c.id)) : null)
          )
        )
      : [el('p', { class: 'history-empty', role: 'status' }, !query ? 'Belum ada percakapan'
          : found?.query === query ? 'Riwayat tidak ditemukan.' : 'Mencari…')])
  );
}
// Titles match right away. The text of the messages is searched on the server.
function searchMessages() {
  paintHistory();
  clearTimeout(searchTimer);
  const query = historySearch.value.trim().toLocaleLowerCase('id');
  if (!query || found?.query === query) return;
  const { vm } = current();
  searchTimer = setTimeout(async () => {
    const own = searchTimer;
    let rows = [];
    try {
      rows = await api('/conversations?q=' + encodeURIComponent(query) + (vm ? '&vm=' + idPath(vm) : ''));
    } catch {}
    if (own !== searchTimer || current().vm !== vm) return;
    found = { query, rows };
    paintHistory();
  }, 250);
}
function searchHistory(open) {
  if (open && narrowScreen.matches) setDrawer(true);
  historySearch.hidden = !open;
  searchButton.setAttribute('aria-expanded', String(open));
  if (open) {
    historySearch.focus();
    historySearch.select();
  } else {
    historySearch.value = '';
    searchButton.focus();
    paintHistory();
  }
}
async function refreshHistory() {
  const { page, vm } = current();
  if (page !== 'chat' || current().speech) return;
  const version = ++historyVersion;
  const rows = await api('/conversations' + scopeQuery(vm));
  if (version === historyVersion && current().vm === vm) {
    historyRows = rows;
    found = null;
    searchMessages();
  }
}
async function fetchProviders() {
  // Managed VMs have their own chat entry and never enter the provider picker.
  const list = (await api('/providers')).filter(p => !p.id.startsWith('gcp-vm-'));
  if (providerCount) {
    const count = list.filter((p) => p.ready).length;
    providerCount.textContent = count || '';
    providerCount.title = count + ' provider aktif';
  }
  return list;
}
function renderVm(vm) {
  if (!banner) return;
  // Power controls do nothing in Cloud Shell. Pengaturan still links to the page.
  serverLink.hidden = !!vm.cloud_shell;
  const seconds = vm.autostop?.seconds_until_stop;
  const warn =
    vm.power_enabled && vm.on_gce && vm.status === 'RUNNING' && seconds != null && seconds <= 300;
  banner.hidden = !warn;
  if (warn)
    banner.replaceChildren(
      el('span', {}, icon('clock'), 'VM akan mati dalam ' + Math.ceil(seconds / 60) + ' menit.'),
      button(
        'Tetap hidupkan',
        null,
        () =>
          guarded(async () => {
            await api('/vm/keepalive', { method: 'POST', body: {} });
            renderVm(await api('/vm'));
          }),
        'small'
      )
    );
}
function navigate() {
  closeNav();
  renderPage();
  main.focus({ preventScroll: true });
  window.scrollTo(0, 0);
}
function settingsPage(signal) {
  const modes = [
    ['system', 'Sistem', 'monitor'],
    ['light', 'Terang', 'sun'],
    ['dark', 'Gelap', 'moon']
  ];
  const options = el('div', { class: 'theme-options' });
  const draw = () => {
    options.replaceChildren(
      ...modes.map(([value, label, glyph]) => {
        const b = button(
          label,
          glyph,
          () => {
            changeTheme(value);
            draw();
          },
          preferredTheme() === value ? 'selected' : ''
        );
        b.setAttribute('aria-pressed', String(preferredTheme() === value));
        return b;
      })
    );
  };
  draw();
  return [
    heading('Pengaturan', 'Atur tampilan dan simpan data dashboard.'),
    panel('Tema', options),
    alertsPanel(),
    backupPanel(),
    releasePanel(signal),
    // In Cloud Shell the page has no navigation entry.
    serverLink.hidden
      ? panel('Server', el('a', { class: 'btn', href: '#server' }, icon('server', 16), 'Lihat status server dashboard'))
      : null,
    auth.enabled
      ? panel(
          'Sesi',
          button('Keluar dari dashboard', 'logout', () =>
            guarded(async () => {
              await api('/auth/logout', { method: 'POST', body: {} });
              login();
            })
          )
        )
      : null
  ];
}
async function renderPage() {
  activeRoute?.abort();
  const control = new AbortController();
  activeRoute = control;
  for (const d of document.querySelectorAll('dialog[open]')) d.close();
  const { page, id, vm, speech, target } = current();
  const [, , glyph] = nav.find(([key]) => key === page);
  const label = speech ? 'Transkripsi suara' : nav.find(([key]) => key === page)[1];
  document.title = auth.app_name || 'LMV';
  // Chat and monitoring open from another page, so that page stays marked.
  const parent = vm ? 'llm' : page === 'chat' ? 'providers' : page === 'monitor' ? 'instances' : page;
  for (const a of document.querySelectorAll('.appbar [data-page], .mainnav [data-page]')) {
    if (a.dataset.page === parent) a.setAttribute('aria-current', 'page');
    else a.removeAttribute('aria-current');
  }
  historyVersion++;
  historyRows = [];
  found = null;
  clearTimeout(searchTimer);
  historySearch.value = '';
  historySearch.hidden = true;
  searchButton.setAttribute('aria-expanded', 'false');
  mobileNav.hidden = menuButton.hidden = page !== 'chat' || !!speech;
  paintHistory();
  if (page === 'chat') guarded(refreshHistory);
  const view = el(
    'div',
    { class: 'page ' + page + '-page' },
    el('p', { class: 'loading' }, 'Memuat ' + label + '…')
  );
  main.replaceChildren(view);
  const ctx = {
    id,
    vm,
    speech,
    target,
    chatRoot: chatRoot(vm),
    scope: scopeQuery(vm),
    draftPrefix: vm ? 'vm/' + vm + '/' : '',
    signal: control.signal,
    refreshHistory,
    fetchProviders,
    renderVm,
    rememberChat(id) {
      if (!control.signal.aborted) history.replaceState(null, '', chatRoot(vm) + '/' + idPath(id));
      paintHistory();
    }
  };
  try {
    if (page === 'settings') view.replaceChildren(...settingsPage(control.signal).filter(Boolean));
    else
      await {
        instances: instancesPage,
        monitor: monitorPage,
        native: nativePage,
        llm: llmPage,
        chat: chatPage,
        providers: providerPage,
        server: serverPage
      }[page](view, ctx);
  } catch (err) {
    if (control.signal.aborted) return;
    view.replaceChildren(
      heading(label, ''),
      panel(
        'Halaman belum bisa dimuat',
        el('p', { class: 'inline-error' }, err.message),
        button('Coba lagi', glyph, navigate)
      )
    );
  }
}
function shell() {
  const session = ++generation;
  clearInterval(vmTimer);
  clearInterval(watchTimer);
  historySearch = el('input', {
    type: 'search',
    id: 'history-search',
    class: 'history-search',
    autocomplete: 'off',
    'aria-label': 'Cari percakapan',
    placeholder: 'Cari percakapan…',
    hidden: true,
    oninput: searchMessages,
    onkeydown: (event) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        searchHistory(false);
      }
    }
  });
  searchButton = button(
    'Cari percakapan',
    'search',
    () => searchHistory(historySearch.hidden),
    'icon-only quiet search-toggle'
  );
  searchButton.title = 'Cari percakapan (Ctrl / ⌘ + K)';
  searchButton.setAttribute('aria-controls', 'history-search');
  searchButton.setAttribute('aria-keyshortcuts', 'Control+k Meta+k');
  searchButton.setAttribute('aria-expanded', 'false');
  historyHost = el('div', { class: 'history-list' });
  mobileNav = el(
    'div',
    { class: 'history-wrap', id: 'chat-history', hidden: true },
    el(
      'nav',
      { class: 'history-block', 'aria-label': 'Riwayat chat' },
      el(
        'div',
        { class: 'history-title' },
        el('h2', {}, 'Riwayat chat'),
        searchButton,
        button('Tutup riwayat', 'close', closeNav, 'history-close icon-only quiet')
      ),
      button('Chat baru', 'plus', newChat),
      historySearch,
      historyHost
    ),
    el('div', { class: 'nav-shade', 'aria-hidden': 'true', onclick: closeNav })
  );
  mobileNav.addEventListener('click', (event) => {
    if (event.target.closest('a')) closeNav();
  });
  providerCount = el('span', { class: 'nav-count' });
  const mainNav = el(
    'nav',
    { class: 'mainnav', 'aria-label': 'Navigasi utama' },
    nav.filter(([, , , short]) => short).map(([page, label, glyph, short]) =>
      el(
        'a',
        { href: '#' + page, class: 'nav-link', 'data-page': page },
        icon(glyph, 20),
        el('span', { class: 'long' }, label),
        el('span', { class: 'short' }, short),
        page === 'providers' ? providerCount : null
      )
    )
  );
  // Stays hidden until /vm tells where the dashboard runs.
  serverLink = mainNav.querySelector('[data-page=server]');
  serverLink.hidden = true;
  themeControl = button(
    'Ganti tema',
    'sun',
    () => {
      changeTheme(document.documentElement.dataset.theme === 'dark' ? 'light' : 'dark');
      if (current().page === 'settings') renderPage();
    },
    'icon-only quiet'
  );
  theme();
  menuButton = button('Buka riwayat chat', 'clock', openNav, 'icon-only quiet history-toggle');
  menuButton.setAttribute('aria-controls', 'chat-history');
  menuButton.setAttribute('aria-expanded', 'false');
  const top = el(
    'header',
    { class: 'appbar' },
    brand(),
    mainNav,
    el(
      'div',
      { class: 'appbar-tools' },
      menuButton,
      themeControl,
      el('a', { href: '#settings', class: 'btn icon-only quiet', 'data-page': 'settings', title: 'Pengaturan', 'aria-label': 'Pengaturan' },
        icon('settings'))
    )
  );
  banner = el('div', { class: 'vm-banner', hidden: true });
  main = el('main', { id: 'workspace', tabindex: '-1' });
  root.replaceChildren(
    el(
      'a',
      {
        href: '#workspace',
        class: 'skip-link',
        onclick: (e) => {
          e.preventDefault();
          main.focus();
        }
      },
      'Ke konten utama'
    ),
    el('div', { class: 'layout' }, top, banner, el('div', { class: 'workspace' }, mobileNav, main))
  );
  setDrawer(false);
  const tick = async () => {
    try {
      const vm = await api('/vm');
      if (generation === session) renderVm(vm);
    } catch {}
  };
  vmTimer = setInterval(tick, 30000);
  tick();
  // Outside Google Cloud these lists stay empty.
  const watch = vmWatcher();
  const check = () => watch().catch(() => {});
  watchTimer = setInterval(check, 15000);
  check();
  guarded(fetchProviders);
  const settingsLink = top.querySelector('[data-page=settings]');
  api('/version').then(({ update }) => {
    if (!update) return;
    settingsLink.classList.add('has-update');
    settingsLink.title = 'Pengaturan · versi baru tersedia';
    settingsLink.setAttribute('aria-label', settingsLink.title);
  }).catch(() => {});
  renderPage();
}
function login() {
  generation++;
  clearChatDrafts();
  document.body.classList.remove('drawer-open');
  clearInterval(vmTimer);
  clearInterval(watchTimer);
  activeRoute?.abort();
  historyRows = [];
  historyVersion++;
  for (const d of document.querySelectorAll('dialog[open]')) d.close();
  const password = el('input', {
    type: 'password',
    name: 'password',
    autocomplete: 'current-password',
    required: true
  });
  const reveal = button('Tampilkan password', 'eye', () => {
    const show = password.type === 'password';
    password.type = show ? 'text' : 'password';
    const label = show ? 'Sembunyikan password' : 'Tampilkan password';
    reveal.replaceChildren(icon(show ? 'eyeoff' : 'eye'));
    reveal.title = label;
    reveal.setAttribute('aria-label', label);
    password.focus();
  }, 'icon-only quiet');
  const submit = el('button', { type: 'submit', class: 'btn primary' }, 'Masuk', icon('arrow'));
  const error = el('p', { role: 'alert', class: 'inline-error' });
  const form = el(
    'form',
    {
      class: 'login-card',
      onsubmit: async (e) => {
        e.preventDefault();
        submit.disabled = true;
        error.textContent = '';
        try {
          await api('/auth/login', { method: 'POST', body: { password: password.value } });
          auth = await api('/auth/status');
          shell();
        } catch (err) {
          error.textContent = err.message;
        } finally {
          submit.disabled = false;
        }
      }
    },
    brand(),
    el('h1', {}, 'Masuk ke workspace'),
    el('div', { class: 'login-password' }, field('Password dashboard', password), reveal),
    error,
    submit
  );
  root.replaceChildren(el('main', { class: 'login' },
    orb('login-art'), form));
  password.focus();
}
window.addEventListener('session-ended', () => {
  if (!document.querySelector('.login')) login();
});
window.addEventListener('hashchange', () => {
  if (document.querySelector('#workspace')) navigate();
});
document.addEventListener('keydown', (e) => {
  if (!main?.isConnected || e.isComposing || document.querySelector('dialog[open]')) return;
  if (current().page === 'chat' && !current().speech && (e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === 'k') {
    e.preventDefault();
    searchHistory(true);
    return;
  }
  if (!mobileNav.classList.contains('open')) return;
  if (e.key === 'Escape') closeNav();
  if (e.key === 'Tab') {
    const items = Array.from(mobileNav.querySelectorAll('a, button, input')).filter(
      (node) => !node.hidden && node.getClientRects().length
    );
    const first = items[0];
    const last = items.at(-1);
    if ((e.shiftKey && document.activeElement === first) || (!e.shiftKey && document.activeElement === last)) {
      e.preventDefault();
      (e.shiftKey ? last : first).focus();
    }
  }
});
async function init() {
  try {
    auth = await api('/auth/status');
    auth.authenticated ? shell() : login();
  } catch (err) {
    root.replaceChildren(
      el(
        'main',
        { class: 'login' },
        panel(
          'Dashboard belum terhubung',
          el('p', {}, err.message),
          button('Coba lagi', 'refresh', init)
        )
      )
    );
  }
}
init();
