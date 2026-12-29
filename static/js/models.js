import { api, request, el, field, opt, idPath, icon, button, dialog } from './ui.js';

const catalog = new Map();
export function clearCatalog() {
  catalog.clear();
}
export function modelPicker(providers, selected = {}, signal, statusChanged = () => {}) {
  const active = providers.filter((p) => p.ready);
  const provider = el(
    'select',
    { 'aria-label': 'Provider' },
    active.length ? null : opt('', 'Pilih provider'),
    active.map((p) => opt(p.id, p.name, p.id === selected.provider_id))
  );
  const input = el('input', {
    type: 'text',
    placeholder: 'Masukkan ID model',
    autocomplete: 'off',
    spellcheck: 'false',
    required: true,
    'aria-label': 'Model'
  });
  const browse = button('Cari model', 'search', openCatalog, 'icon-only browse-model');
  browse.setAttribute('aria-haspopup', 'dialog');
  const modelField = el('div', { class: 'model-entry' }, field('Model', input), browse);
  const view = el('div', { class: 'model-picker' }, field('Provider', provider), modelField);
  let models = [], loading = false, error = '', revision = 0, redraw;
  let edited = false, offline = false;
  input.addEventListener('input', () => { edited = true; });
  const setOffline = (value) => {
    if (offline === value) return;
    offline = value;
    statusChanged();
  };

  function openCatalog() {
    if (input.disabled) return;
    const search = el('input', {
      type: 'search', placeholder: 'Cari atau masukkan ID model…',
      'aria-label': 'Cari ID model', autocomplete: 'off', spellcheck: 'false'
    });
    const status = el('p', { class: 'model-count', role: 'status' });
    const results = el('div', { class: 'model-results' });
    const modal = dialog('Pilih model', search, status, results);
    modal.classList.add('model-dialog');
    let limit = 40;
    const select = (id) => {
      input.value = id;
      input.dispatchEvent(new Event('input', { bubbles: true }));
      input.dispatchEvent(new Event('change', { bubbles: true }));
      modal.close();
    };
    function draw() {
      const term = search.value.trim();
      const query = term.toLowerCase();
      const matches = models.filter((id) => id.toLowerCase().includes(query));
      const visible = matches.slice(0, limit);
      const name = provider.selectedOptions[0]?.textContent || 'Provider';
      const count = matches.length + ' model' + (term ? ' cocok' : ' tersedia');
      const state = loading ? ' · Memuat katalog…' : error ? ' · Katalog daring tidak tersedia' : '';
      status.textContent = name + ' · ' + count + state;
      status.title = error;
      results.replaceChildren(...visible.map((id) => el(
        'button', {
          type: 'button', class: 'model-row', 'aria-pressed': String(id === input.value),
          onclick: () => select(id)
        },
        el('span', {}, id), id === input.value ? icon('check', 16) : null
      )));
      if (matches.length > visible.length) {
        results.append(button('Tampilkan lebih banyak', null, () => {
          const firstNew = visible.length;
          limit += 40;
          draw();
          results.children[firstNew]?.focus();
        }, 'quiet'));
      }
      if (term && !models.includes(term)) {
        results.append(el('button', { type: 'button', class: 'model-row custom-model', onclick: () => select(term) },
          icon('plus', 15), el('span', {}, 'Gunakan ID “' + term + '”')));
      } else if (!visible.length && !loading) {
        results.append(el('p', { class: 'empty' }, 'Masukkan ID model di kolom pencarian untuk menggunakannya.'));
      }
    }
    redraw = draw;
    search.oninput = () => { limit = 40; draw(); };
    search.onkeydown = (event) => {
      if (event.key === 'ArrowDown') {
        event.preventDefault();
        results.querySelector('button')?.focus();
      } else if (event.key === 'Enter') {
        event.preventDefault();
        results.querySelector('button')?.click();
      }
    };
    modal.addEventListener('close', () => { redraw = null; }, { once: true });
    draw();
    search.focus();
  }

  const fill = async (initial = '', recheck = false) => {
    const current = ++revision;
    const id = provider.value;
    const p = active.find((item) => item.id === id);
    models = p?.models || [];
    loading = !!p && !p.managed;
    error = '';
    edited = false;
    if (!recheck) setOffline(false);
    input.disabled = !p;
    input.readOnly = !!p?.managed;
    browse.hidden = !!p?.managed;
    input.value = (p?.managed ? models[0] : initial || models[0]) || '';
    if (!p || p.managed) return;
    let pending = catalog.get(id);
    if (!pending) {
      pending = api('/providers/' + idPath(id) + '/models');
      catalog.set(id, pending);
    }
    try {
      const result = await pending;
      if (result.error && catalog.get(id) === pending) catalog.delete(id);
      if (signal?.aborted || revision !== current) return;
      models = result.models || models;
      error = result.error || '';
      if (!input.value && !edited) input.value = models[0] || '';
      setOffline(!!result.offline);
    } catch (err) {
      if (catalog.get(id) === pending) catalog.delete(id);
      if (signal?.aborted || revision !== current) return;
      error = err.message;
    }
    loading = false;
    redraw?.();
  };
  provider.addEventListener('change', () => fill());
  fill(active.some((p) => p.id === selected.provider_id) ? selected.model : '');
  return {
    view,
    provider,
    input,
    offline: () => offline,
    recheck: () => fill(input.value, true),
    value() {
      if (!provider.value) throw new Error('Aktifkan provider di halaman Provider.');
      if (!input.value.trim()) {
        input.focus();
        throw new Error('Masukkan ID model.');
      }
      return { provider_id: provider.value, model: input.value.trim() };
    }
  };
}
// The signal only ends reading. The request itself always reaches the server, because it
// also stores the question. `track` gets a promise for that part.
export async function stream(payload, signal, receive, scope = '', track = () => {}) {
  const sent = request('/chat/stream' + scope, { method: 'POST', body: payload });
  track(sent);
  const reader = (await sent).body.pipeThrough(new TextDecoderStream()).getReader();
  const leave = () => { reader.cancel().catch(() => {}); };
  if (signal.aborted) leave();
  signal.addEventListener('abort', leave, { once: true });
  let buffer = '',
    terminal = false;
  const parse = (frame) => {
    const lines = frame
      .split(/\r?\n/)
      .filter((line) => line.startsWith('data:'))
      .map((line) => line.slice(5).trimStart());
    if (!lines.length) return;
    const event = JSON.parse(lines.join('\n'));
    terminal ||= event.type === 'done' || event.type === 'error';
    receive(event);
  };
  try {
    while (!terminal) {
      const { value, done } = await reader.read();
      signal.throwIfAborted();
      buffer += value || '';
      let boundary;
      while ((boundary = /\r?\n\r?\n/.exec(buffer))) {
        parse(buffer.slice(0, boundary.index));
        buffer = buffer.slice(boundary.index + boundary[0].length);
      }
      if (done) {
        if (buffer.trim()) parse(buffer);
        if (!terminal) throw new Error('Koneksi terputus sebelum model selesai merespons.');
        break;
      }
    }
  } finally {
    signal.removeEventListener('abort', leave);
    reader.releaseLock();
  }
}
export function applyEvent(message, event) {
  if (event.type === 'delta') {
    message.content += event.content || '';
    message.reasoning += event.reasoning || '';
  } else if (event.type === 'done') {
    message.content = event.content ?? message.content;
    message.reasoning = event.reasoning ?? message.reasoning;
  } else if (event.type === 'error') message.error = event.message || 'Permintaan gagal.';
  if (event.metrics) message.metrics = event.metrics;
}
export const textContent = (content) =>
  Array.isArray(content)
    ? content
        .filter((part) => part.type === 'text')
        .map((part) => part.text)
        .join('\n')
    : String(content ?? '');
// Reasoning can come in its own field or inside the answer.
function split(message) {
  const notes = [message.reasoning || ''];
  const answer = textContent(message.content)
    .replace(/<think>([\s\S]*?)(?:<\/think>|$)/gi, (_, value) => {
      notes.push(value);
      return '';
    })
    .trim();
  return { answer, reasoning: notes.filter(Boolean).join('\n') };
}
const reasoningNode = (text) => el(
  'details',
  { class: 'reasoning' },
  el('summary', {}, 'Penalaran model'),
  el('div', { class: 'plain-text' }, text)
);
function answerNode(answer) {
  if (!window.marked || !window.DOMPurify) return el('div', { class: 'plain-text' }, answer);
  const md = el('div', { class: 'markdown' });
  md.innerHTML = window.DOMPurify.sanitize(window.marked.parse(answer), {
    ALLOWED_TAGS: [
      'p',
      'br',
      'hr',
      'h1',
      'h2',
      'h3',
      'h4',
      'h5',
      'h6',
      'a',
      'strong',
      'em',
      'del',
      's',
      'ul',
      'ol',
      'li',
      'pre',
      'code',
      'blockquote',
      'table',
      'thead',
      'tbody',
      'tr',
      'th',
      'td'
    ],
    ALLOWED_ATTR: ['href', 'title', 'class', 'start', 'align']
  });
  for (const a of md.querySelectorAll('a')) {
    a.rel = 'noopener noreferrer';
    a.target = '_blank';
  }
  for (const code of md.querySelectorAll('pre code')) window.hljs?.highlightElement(code);
  return md;
}
export function formatted(message) {
  const node = el('div', { class: 'response' });
  if (message.role === 'user') {
    node.append(el('div', { class: 'plain-text' }, textContent(message.content)));
    for (const part of Array.isArray(message.content) ? message.content : []) {
      if (
        part.type === 'image_url' &&
        /^data:image\/(png|jpeg|webp|gif);base64,/i.test(part.image_url?.url)
      ) {
        node.append(
          el('img', { class: 'attached', src: part.image_url.url, alt: 'Lampiran gambar' })
        );
      }
    }
    return node;
  }
  const { answer, reasoning } = split(message);
  if (reasoning) node.append(reasoningNode(reasoning));
  if (answer) node.append(answerNode(answer));
  if (message.error) node.append(el('p', { class: 'inline-error' }, message.error));
  return node;
}

// Where the text can be cut so that what comes before no longer changes: after an empty
// line outside a code block, unless the next line may continue a list or quote.
export function settledLength(text, from = 0) {
  let cut = from, at = from, fence = '', blank = false;
  while (at < text.length) {
    const newline = text.indexOf('\n', at);
    const line = text.slice(at, newline < 0 ? text.length : newline);
    // The last line can still grow into a list item, so it is not a place to cut yet.
    if (blank && !fence && newline >= 0 && /^(?![*+-]\s|\d+[.)]\s|>)\S/.test(line)) cut = at;
    const mark = /^ {0,3}(`{3,}|~{3,})(.*)$/.exec(line);
    if (!fence && mark) fence = mark[1];
    else if (fence && mark && mark[1][0] === fence[0] && mark[1].length >= fence.length && !mark[2].trim()) fence = '';
    blank = !line.trim();
    if (newline < 0) break;
    at = newline + 1;
  }
  return cut;
}

// An answer that is still being written. Finished paragraphs stay in place and only the
// end is drawn again. The page draws the whole answer once more when it is complete.
export function liveAnswer(message) {
  const node = el('div', { class: 'response' });
  let settled = '', tail = [], notes, body;
  function update() {
    const { answer, reasoning } = split(message);
    if (reasoning) {
      if (!notes) node.prepend(notes = reasoningNode(reasoning));
      else if (notes.lastChild.textContent !== reasoning) notes.lastChild.textContent = reasoning;
    }
    if (body && !answer.startsWith(settled)) {
      body.remove();
      body = null;
      settled = '';
    }
    if (answer) {
      if (!body) {
        if (notes) notes.after(body = el('div', { class: 'markdown' }));
        else node.prepend(body = el('div', { class: 'markdown' }));
        tail = [];
      }
      for (const old of tail) old.remove();
      const cut = settledLength(answer, settled.length);
      if (cut > settled.length) {
        body.append(...answerNode(answer.slice(settled.length, cut)).childNodes);
        settled = answer.slice(0, cut);
      }
      tail = [...answerNode(answer.slice(cut)).childNodes];
      body.append(...tail);
    }
    if (message.error && !node.querySelector('.inline-error'))
      node.append(el('p', { class: 'inline-error' }, message.error));
  }
  update();
  return { node, update };
}
