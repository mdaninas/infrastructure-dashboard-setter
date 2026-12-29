import {
  el,
  icon,
  button,
  group,
  field,
  dialog,
  api,
  copyText,
  guarded,
  notify,
  download,
  store,
  idPath,
  pause,
  num
} from '../ui.js';
import { modelPicker, stream, applyEvent, formatted, liveAnswer, textContent } from '../models.js';

import { fitMessages, imageData } from '../images.js';
import { dictation, transcriptionPage } from '../speech.js';
import { orb } from '../orb.js';
import { contextOf } from './compute.js';

const samples = [
  [
    'code',
    'Tulis kode',
    'Hitung frekuensi kata di Python.',
    'Tulis fungsi Python untuk menghitung frekuensi kata dan sertakan satu contoh uji.'
  ],
  [
    'logic',
    'Uji logika',
    'Pecahkan teka-teki tiga kotak.',
    'Tiga kotak berlabel apel, jeruk, dan campuran. Semua label salah. Bagaimana menentukan isi setiap kotak dengan mengambil satu buah?'
  ],
  ['text', 'Buat ringkasan', 'Padatkan teks menjadi tiga poin.', 'Ringkas teks berikut dalam tiga poin utama.\n\n']
];
const locks = {
  vm: 'VM belum siap menjawab. Periksa statusnya di LLM VM.',
  none: 'Belum ada inferensi yang aktif. Deploy model ke GCP atau hubungkan provider untuk mulai chat.',
  offline: 'Server model tidak dapat dihubungi. Nyalakan servernya atau pilih provider lain.'
};
const pendingSaves = new Map();
const draftPrefix = 'llm.dashboard.draft/';
const draftImages = new Map();

export function allowsChatImages(vm) {
  return !vm || vm.task === 'vision' || vm.task === 'image-classification';
}

// Returns why chat is closed, or null when a model can answer.
export function chatLock({ vm, providers = [], offline = false }) {
  if (vm) return vm.status === 'ready' ? null : 'vm';
  if (!providers.some((p) => p.ready)) return 'none';
  return offline ? 'offline' : null;
}

// Tokens in the latest exchange once they fill most of the model's context, else null.
export function nearlyFull(messages, context) {
  const metrics = messages.at(-1)?.metrics;
  if (!context || metrics?.prompt_tokens == null || metrics.completion_tokens == null) return null;
  const used = metrics.prompt_tokens + metrics.completion_tokens;
  return used >= context * 0.8 ? used : null;
}

// What this page last read from the server, so a page that is behind cannot replace newer messages.
export function seenOf(messages) {
  const last = messages.at(-1);
  return { count: messages.length, last: last ? textContent(last.content) : '' };
}

export function chatContent(text, attachments) {
  if (!attachments.length) return text;
  return [
    ...(text ? [{ type: 'text', text }] : []),
    ...attachments.map(f => ({ type: 'image_url', image_url: { url: f.data } }))
  ];
}

export function discardChatDraft(id = '') {
  draftImages.delete(id);
  try {
    sessionStorage.removeItem(draftPrefix + id);
  } catch {}
}

export function clearChatDrafts() {
  draftImages.clear();
  try {
    for (const key of Object.keys(sessionStorage)) {
      if (key.startsWith(draftPrefix)) sessionStorage.removeItem(key);
    }
  } catch {}
}

// Send only the fields that changed. Messages can hold many photos.
function save(p, scope, keys, extra = {}) {
  const payload = JSON.parse(JSON.stringify({ ...Object.fromEntries(keys.map((key) => [key, p[key]])), ...extra }));
  const task = (pendingSaves.get(p.id) || Promise.resolve())
    .catch(() => {})
    .then(() => api('/conversations/' + idPath(p.id) + scope, { method: 'PUT', body: payload }));
  hold(p.id, task);
  return task;
}
// Opening the chat again waits until the server has the change.
function hold(id, task) {
  pendingSaves.set(id, task);
  const done = () => {
    if (pendingSaves.get(id) === task) pendingSaves.delete(id);
  };
  task.then(done, done);
}
function settings(params, apply) {
  const form = el('form', { class: 'stack' });
  const controls = {};
  const add = (key, label, control) => {
    control.value = params[key] ?? '';
    controls[key] = control;
    return field(label, control);
  };
  form.append(
    add(
      'system',
      'System prompt',
      el('textarea', { rows: 3, placeholder: 'Instruksi untuk model…' })
    )
  );
  const fields = [
    ['temperature', 'Temperature', 0, 2, 'any'],
    ['top_p', 'Top P', 0, 1, 'any'],
    ['max_tokens', 'Maksimum token', 1, null, 1],
    ['seed', 'Seed', null, null, 1],
    ['frequency_penalty', 'Frequency penalty', -2, 2, 'any'],
    ['presence_penalty', 'Presence penalty', -2, 2, 'any'],
    ['top_k', 'Top K', 0, null, 1]
  ];
  form.append(
    el(
      'div',
      { class: 'form-grid' },
      fields.map(([key, label, min, max, step]) =>
        add(
          key,
          label,
          el('input', { type: 'number', min, max, step, placeholder: 'Default provider' })
        )
      )
    ),
    add('stop', 'Stop sequence (satu per baris)', el('textarea', { rows: 2 }))
  );
  const extra = el('textarea', { rows: 3, class: 'mono', placeholder: '{}' });
  form.append(add('extra_body', 'Parameter JSON tambahan', extra));
  if (typeof params.extra_body === 'object' && params.extra_body)
    extra.value = JSON.stringify(params.extra_body, null, 2);
  const submit = el('button', { type: 'submit', class: 'btn primary' }, 'Simpan parameter');
  form.append(submit);
  const modal = dialog('Parameter model', form);
  form.addEventListener('submit', (e) => {
    e.preventDefault();
    guarded(async () => {
      const data = {};
      for (const [key, input] of Object.entries(controls)) {
        if (!input.value.trim()) continue;
        data[key] = input.type === 'number' ? input.valueAsNumber : input.value;
      }
      if (data.extra_body) {
        try {
          data.extra_body = JSON.parse(data.extra_body);
        } catch {
          throw new Error('Parameter tambahan harus berisi JSON yang valid.');
        }
        if (
          !data.extra_body ||
          typeof data.extra_body !== 'object' ||
          Array.isArray(data.extra_body)
        )
          throw new Error('Parameter tambahan harus berupa objek JSON.');
      }
      await apply(data);
      modal.close();
    });
  });
}
export async function chatPage(view, ctx) {
  if (ctx.id && pendingSaves.has(ctx.id)) await pendingSaves.get(ctx.id);
  const { scope, signal } = ctx;
  const vm = ctx.vm ? (await api('/cloud/vms', { signal })).deployments.find(r => r.id === ctx.vm) : null;
  if (ctx.vm && !vm) throw new Error('VM ini tidak ditemukan dalam project aktif.');
  if (vm && (vm.task === 'speech') !== ctx.speech) throw new Error('Buka layanan dari kartu VM yang sesuai.');
  if (ctx.speech) return transcriptionPage(view, vm, signal);
  const providers = vm ? [] : await ctx.fetchProviders();
  const singleInput = ['classification', 'image-classification', 'embedding', 'seq2seq'].includes(vm?.task);
  const classifyImage = vm?.task === 'image-classification';
  const allowImages = allowsChatImages(vm);
  const existing = ctx.id ? await api('/conversations/' + idPath(ctx.id) + scope, { signal }) : null;
  if (signal.aborted) return;
  const fixed = vm && { provider_id: 'gcp-vm-' + vm.id, model: vm.model };
  if (vm && existing && (existing.provider_id !== fixed.provider_id || existing.model !== vm.model))
    throw new Error('Percakapan ini berasal dari VM lain.');
  const preference = store.get('model', {});
  const doc = existing || {
    title: 'Percakapan baru', messages: [], params: {},
    ...(fixed || (preference.provider_id?.startsWith('gcp-vm-') ? {} : preference))
  };
  // The picker reports a server that stops or starts answering.
  const picker = vm ? null : modelPicker(providers, doc, signal, () => drawLock());
  const locked = () => chatLock({ vm, providers, offline: picker?.offline() });
  function targetModel() {
    const reason = locked();
    if (reason) throw new Error(locks[reason]);
    return fixed || picker.value();
  }
  const draftKey = () => ctx.draftPrefix + (doc.id || '');
  const ownPath = (rest = '') => '/conversations/' + idPath(doc.id) + rest + scope;
  // How many messages at the start of the chat the server has in the same form.
  let stored = doc.messages.length;
  let seen = seenOf(doc.messages);
  let controller,
    answering = false, // The server has started an answer and finishes it without this page.
    stopping = false,
    busy = false,
    attachments = allowImages ? draftImages.get(draftKey()) || [] : [],
    loadingImages = 0;
  const stage = el('div', { class: 'chat-transcript', role: 'region', 'aria-label': 'Isi percakapan', tabindex: '0' });
  const input = el('textarea', {
    class: 'chat-input',
    rows: 1,
    'aria-label': 'Pesan',
    placeholder: 'Tulis pesan untuk model…'
  });
  try {
    input.value = sessionStorage.getItem(draftPrefix + draftKey()) || '';
  } catch {}
  function rememberDraft() {
    if (ctx.signal.aborted) return;
    const id = draftKey();
    if (attachments.length) draftImages.set(id, attachments);
    else draftImages.delete(id);
    try {
      if (input.value) sessionStorage.setItem(draftPrefix + id, input.value);
      else sessionStorage.removeItem(draftPrefix + id);
    } catch {}
  }
  const attached = el('div', { class: 'attachment-list' });
  function drawAttachments() {
    attached.replaceChildren(
      ...attachments.map((file, i) =>
        el(
          'span',
          { class: 'file-chip' },
          el('img', { class: 'chat-preview', src: file.data, alt: file.name }),
          el('span', { class: 'file-name', title: file.name }, file.name),
          button(
            'Lepas ' + file.name,
            'close',
            () => {
              attachments.splice(i, 1);
              rememberDraft();
              drawAttachments();
              updateSend();
            },
            'icon-only quiet tiny'
          )
        )
      )
    );
  }
  async function addImages(files) {
    if (busy || input.readOnly || signal.aborted || !allowImages || locked()) return;
    if (classifyImage && files.length + attachments.length > 1)
      return notify('Gunakan satu gambar per klasifikasi.', true);
    loadingImages++;
    updateSend();
    try {
      for (const f of files) {
        if (!['image/png', 'image/jpeg', 'image/webp', 'image/gif'].includes(f.type)) {
          notify('Gunakan gambar PNG, JPEG, WebP, atau GIF.', true);
          continue;
        }
        if (f.size > 20 * 1024 ** 2) throw new Error('Gambar terlalu besar. Gunakan gambar di bawah 20 MB.');
        const data = await imageData(f);
        if (signal.aborted) return;
        if (attachments.reduce((n,a) => n + a.data.length, data.length) > 30 * 1024 ** 2)
          throw new Error('Batas lampiran tercapai. Kurangi ukuran gambar.');
        attachments.push({ name: f.name || 'Gambar ' + (attachments.length + 1), data });
        rememberDraft();
        drawAttachments();
      }
    } catch (err) {
      if (!signal.aborted) notify(err.message, true);
    } finally {
      loadingImages--;
      updateSend();
    }
  }
  const file = el('input', {
    type: 'file', accept: 'image/png,image/jpeg,image/webp,image/gif', multiple: true, hidden: true,
    onchange: () => {
      const files = Array.from(file.files);
      file.value = '';
      addImages(files);
    }
  });
  document.addEventListener('paste', e => {
    if (busy || locked() || e.defaultPrevented || document.querySelector('dialog[open]') ||
        (e.target !== input && e.target.closest?.('input,textarea,select,[contenteditable]'))) return;
    const { files, items } = e.clipboardData || {};
    const images = (files?.length ? Array.from(files) : Array.from(items || [], item => item.getAsFile()))
      .filter(f => f?.type.startsWith('image/'));
    if (!images.length) return;
    if (!allowImages) return notify('Model VM ini tidak mendukung gambar.', true);
    e.preventDefault();
    input.focus({ preventScroll: true });
    addImages(images);
  }, { signal });
  const attach = button('Lampirkan gambar', 'attach', () => file.click(), 'quiet chat-attach');
  attach.hidden = !allowImages;
  attach.title = 'Lampirkan gambar atau tempel dengan Ctrl+V';
  const voice = dictation(input, signal, updateSend);
  const send = button(
    'Kirim pesan',
    'send',
    () => guarded(busy ? stopAnswer : submit),
    'primary chat-send'
  );
  const status = el('span', { class: 'chat-progress', role: 'status' });
  const keyHint = el('span', { class: 'chat-keys' },
    el('kbd', {}, 'Enter'), 'kirim', el('span', { 'aria-hidden': 'true' }, '·'),
    el('kbd', {}, 'Shift + Enter'), 'baris baru'
  );
  function updateSend() {
    send.disabled = !busy && (!!locked() || voice.active() || loadingImages > 0 ||
      (classifyImage ? !attachments.length : !input.value.trim() && !attachments.length));
    const label = busy ? 'Model sedang merespons…' : loadingImages ? 'Memuat gambar…' : '';
    if (status.textContent !== label) status.textContent = label;
    keyHint.hidden = busy || loadingImages > 0;
    attach.disabled = busy || loadingImages > 0;
  }
  function resizeInput() {
    input.style.height = 'auto';
    input.style.height = input.scrollHeight + 'px';
  }
  input.addEventListener('input', () => {
    rememberDraft();
    resizeInput();
    updateSend();
  });
  function setBusy(value) {
    busy = value;
    voice.button.disabled = value;
    if (picker) {
      picker.provider.disabled = value || !providers.some((p) => p.ready);
      picker.input.disabled = value || !picker.provider.value;
    }
    send.replaceChildren(el('span', {}, value ? 'Hentikan' : 'Kirim'), icon(value ? 'stop' : 'send', 16));
    send.title = value ? 'Hentikan respons' : 'Kirim pesan';
    send.setAttribute('aria-label', send.title);
    updateSend();
    settingsButton.disabled = value;
    more.disabled = value || !doc.id;
  }
  function drawLock() {
    // Let a response that is already running finish before closing the composer.
    if (busy) return;
    const reason = locked();
    composer.hidden = !!reason;
    lock.hidden = !reason;
    if (!reason) resizeInput();
    else if (voice.active()) voice.button.click();
    lock.replaceChildren(...(reason ? [
      el('p', { role: 'status' }, icon('alert', 16), locks[reason]),
      reason === 'vm' ? el('a', { class: 'btn primary', href: '#llm' }, icon('server', 16), 'LLM VM')
        : group(
            reason === 'offline'
              ? button('Periksa lagi', 'refresh', recheck, 'primary')
              : el('a', { class: 'btn primary', href: '#llm' }, icon('server', 16), 'Deploy model ke GCP'),
            el('a', { class: 'btn', href: '#providers' }, icon('provider', 16),
              reason === 'offline' ? 'Kelola provider' : 'Hubungkan provider'))
    ] : []));
    updateSend();
    const used = reason ? null : nearlyFull(doc.messages, vm && contextOf(vm));
    full.hidden = used == null;
    if (used != null) full.replaceChildren(
      el('p', { role: 'status' }, icon('alert', 16), 'Percakapan hampir penuh: ' + num(used) + ' dari ' + num(contextOf(vm)) +
        ' token. Setelah penuh, model bisa melupakan pesan lama atau menolak menjawab.'),
      el('a', { class: 'btn small', href: ctx.chatRoot }, 'Chat baru'));
    const position = stage.scrollTop;
    replaceMessages();
    stage.scrollTop = position;
  }
  async function recheck({ currentTarget }) {
    currentTarget.disabled = true;
    await picker.recheck();
    currentTarget.disabled = false;
    if (picker.offline() && !signal.aborted) notify('Server model masih belum merespons.', true);
  }
  function drawEmpty() {
    const open = !locked();
    const taskHint = {
      vision: 'Tempel gambar dengan Ctrl+V atau tulis pesan.',
      'image-classification': 'Tempel satu gambar dengan Ctrl+V untuk melihat prediksi kelas.',
      classification: 'Kirim teks untuk melihat prediksi kelas.',
      embedding: 'Kirim teks untuk menghasilkan vektor embedding.',
      seq2seq: 'Masukkan teks sesuai tugas model, misalnya untuk diterjemahkan atau diringkas.'
    }[vm?.task];
    return el(
      'div',
      { class: 'chat-welcome' },
      orb('chat-orbit'),
      el('h2', {}, open ? 'Apa yang ingin Anda uji?' : 'Chat belum tersedia'),
      el(
        'p',
        {},
        open
          ? taskHint || 'Tulis prompt sendiri atau mulai dari salah satu contoh.'
          : 'Pesan bisa dikirim setelah ada model yang siap menjawab. Riwayat tetap dapat dibaca.'
      ),
      open && (!taskHint || vm.task === 'vision')
        ? el(
            'div',
            { class: 'chat-prompts' },
            samples.map(([glyph, label, hint, text]) =>
              el(
                'button',
                {
                  type: 'button',
                  onclick: () => {
                    input.value = text;
                    input.dispatchEvent(new Event('input'));
                    input.focus({ preventScroll: true });
                    input.setSelectionRange(text.length, text.length);
                  }
                },
                el('span', { class: 'chat-prompt-icon' }, icon(glyph, 18)),
                el('span', { class: 'chat-prompt-copy' },
                  el('strong', {}, label), el('span', {}, hint)
                ),
                icon('arrow', 13)
              )
            )
          )
        : null
    );
  }
  function replaceMessages() {
    stage.replaceChildren(
      ...(doc.messages.length ? doc.messages.map((m, i) => messageNode(m, i)) : [drawEmpty()])
    );
  }
  function copy(text) {
    guarded(() => copyText(text, 'Pesan disalin.'));
  }
  function messageNode(m, i) {
    const user = m.role === 'user';
    const title = user ? 'Anda' : m.model || doc.model || 'Model';
    const node = el(
      'article',
      { class: 'message' + (user ? ' user' : '') },
      el(
        'div',
        { class: 'message-title' },
        el('span', { class: 'avatar' + (user ? '' : ' ai') }, icon(user ? 'chat' : 'brand', user ? 14 : 24)),
        title
      ),
      formatted(m)
    );
    if (!busy) {
      const tools = group(
        button('Salin pesan', 'copy', () => copy(textContent(m.content)), 'icon-only quiet small')
      );
      if (!locked() && user)
        tools.append(
          button('Edit dan kirim ulang', 'edit', () => editAt(i), 'icon-only quiet small')
        );
      else if (!locked() && i === doc.messages.length - 1)
        tools.append(
          button(
            'Buat ulang respons',
            'refresh',
            () =>
              guarded(async () => {
                targetModel();
                const kept = doc.messages.slice(0, -1);
                await prepare(kept);
                doc.messages = kept;
                await generate();
              }),
            'icon-only quiet small'
          )
        );
      node.append(tools);
    }
    return node;
  }
  function editAt(i) {
    const m = doc.messages[i];
    const edit = el('textarea', { rows: 5, value: textContent(m.content), required: true });
    const form = el(
      'form',
      { class: 'stack' },
      field('Pesan', edit),
      el('p', { class: 'muted' }, 'Pesan dan respons sesudahnya akan diganti.'),
      el('button', { type: 'submit', class: 'btn primary' }, 'Kirim ulang')
    );
    const modal = dialog('Edit pesan', form);
    form.onsubmit = (e) => {
      e.preventDefault();
      guarded(async () => {
        targetModel();
        const value = edit.value.trim();
        if (!value) return;
        const content = Array.isArray(m.content)
          ? [{ type: 'text', text: value }, ...m.content.filter((p) => p.type !== 'text')]
          : value;
        const kept = [...doc.messages.slice(0, i), { ...m, content }];
        await prepare(kept);
        stored = Math.min(stored, i);
        doc.messages = kept;
        modal.close();
        await generate();
      });
    };
  }
  // The server now has the same messages as this page.
  function synced() {
    stored = doc.messages.length;
    seen = seenOf(doc.messages);
  }
  async function create() {
    const created = await api('/conversations' + scope, { method: 'POST', body: doc });
    doc.id = created.id;
    synced();
    if (!ctx.signal.aborted) {
      discardChatDraft(ctx.draftPrefix);
      rememberDraft();
    }
    ctx.rememberChat(doc.id);
    guarded(ctx.refreshHistory);
  }
  async function generate() {
    const target = targetModel();
    Object.assign(doc, target);
    if (!vm) store.set('model', target);
    const message = { role: 'assistant', content: '', reasoning: '', model: target.model };
    controller = new AbortController();
    const local = controller;
    // Leaving the page only stops watching. The server still finishes and saves the answer.
    const leave = () => local.abort();
    ctx.signal.addEventListener('abort', leave, { once: true });
    answering = stopping = false;
    let finished = false;
    setBusy(true);
    replaceMessages();
    try {
      if (!doc.id) await create();
      // A change of title or parameters may still be on its way.
      else await pendingSaves.get(doc.id)?.catch(() => {});
      if (local.signal.aborted) return;
      stored = Math.min(stored, doc.messages.length);
      const turn = { keep: stored, add: doc.messages.slice(stored), last_only: singleInput, seen };
      const update = showAnswer(message);
      await stream(
        { ...target, turn, params: doc.params, ref_id: doc.id },
        local.signal,
        (ev) => {
          applyEvent(message, ev);
          finished ||= ev.type === 'done' || ev.type === 'error';
          if (!answering) {
            answering = true;
            if (stopping) guarded(stopAnswer);
          }
          update();
        }, scope, (sent) => hold(doc.id, sent.catch(() => {}))
      );
      synced();
    } catch (err) {
      if (ctx.signal.aborted) return;
      if (doc.id && err.status === 409 && (await catchUp(message))) return;
      // The connection can drop while the server still has the answer.
      if (doc.id && !finished && !err.status && err.name !== 'AbortError' && (await rejoin(message))) return;
      if (!doc.messages.includes(message)) doc.messages.push(message);
      message.error = err.name === 'AbortError' ? 'Respons dihentikan.' : err.message;
      // After a conflict another tab has the newer messages, so do not replace them.
      if (doc.id && err.status !== 409) {
        try {
          await save(doc, scope, ['provider_id', 'model', 'params', 'messages'], { seen });
          synced();
        } catch (e) {
          if (e.status !== 409 || !(await catchUp(message))) notify(e.message, true);
        }
      }
    } finally {
      ctx.signal.removeEventListener('abort', leave);
      settle();
    }
  }
  // Nothing may be added to the message while its photos are reduced.
  async function prepare(messages) {
    loadingImages++;
    input.readOnly = true;
    updateSend();
    try {
      stored = Math.min(stored, await fitMessages(messages));
    } finally {
      loadingImages--;
      input.readOnly = false;
      updateSend();
    }
  }
  // Adds the answer to the page and returns a function that redraws it as it grows.
  function showAnswer(message) {
    doc.messages.push(message);
    const row = messageNode(message, doc.messages.length - 1);
    const live = liveAnswer(message);
    row.querySelector('.response').replaceWith(live.node);
    stage.append(row);
    stage.scrollTop = stage.scrollHeight;
    let waiting = false;
    const draw = () => {
      waiting = false;
      if (!row.isConnected) return;
      const start = performance.now();
      const nearBottom = stage.scrollHeight - stage.scrollTop - stage.clientHeight < 80;
      live.update();
      if (nearBottom) stage.scrollTop = stage.scrollHeight;
      // A long code block or a slow phone gets fewer redraws, so the page stays responsive.
      rest = Math.min(1000, (performance.now() - start) * 3);
    };
    let rest = 0;
    return () => {
      if (waiting) return;
      waiting = true;
      if (rest < 16) requestAnimationFrame(draw);
      else setTimeout(() => requestAnimationFrame(draw), rest);
    };
  }
  function settle() {
    if (ctx.signal.aborted) return;
    const atEnd = stage.scrollHeight - stage.scrollTop - stage.clientHeight < 80;
    const readingPosition = stage.scrollTop;
    answering = false;
    setBusy(false);
    drawLock();
    stage.scrollTop = atEnd ? stage.scrollHeight : readingPosition;
    if (!matchMedia('(pointer: coarse)').matches) input.focus({ preventScroll: true });
  }
  async function stopAnswer() {
    stopping = true;
    if (answering) await api(ownPath('/stop'), { method: 'POST', body: {} });
    // Before the first event there may be nothing on the server to stop yet.
    else if (!doc.id) controller?.abort();
  }
  // Follows an answer that this page did not start or lost sight of.
  async function follow(message) {
    answering = true;
    stopping = false;
    setBusy(true);
    replaceMessages();
    const update = showAnswer(message);
    let failures = 0;
    while (!ctx.signal.aborted) {
      await pause(1000, ctx.signal);
      if (ctx.signal.aborted) return;
      try {
        const state = await api(ownPath('/answer'), { signal });
        if (!state.answering) {
          const { messages } = await api(ownPath(), { signal });
          doc.messages = messages;
          synced();
          return;
        }
        failures = 0;
        Object.assign(message, state.answering);
        update();
      } catch (err) {
        if (ctx.signal.aborted) return;
        if (++failures < 10) continue;
        message.error = err.message + ' Muat ulang halaman untuk melihat jawabannya.';
        return;
      }
    }
  }
  // True when the server has the answer or is still writing it.
  async function rejoin(message) {
    const asked = doc.messages.filter((m) => m !== message);
    for (let i = 0; i < 5 && !ctx.signal.aborted; i++) {
      try {
        const latest = await api(ownPath(), { signal });
        const same = (count) =>
          JSON.stringify(seenOf(latest.messages.slice(0, count))) === JSON.stringify(seenOf(asked.slice(0, count)));
        const taken = latest.messages.length >= asked.length && same(asked.length);
        if (!latest.answering && (!taken || latest.messages.at(-1)?.role !== 'assistant')) {
          if (taken && latest.messages.length === asked.length) seen = seenOf(latest.messages);
          return false;
        }
        doc.messages = latest.messages;
        synced();
        if (latest.answering) await follow(latest.answering);
        return true;
      } catch {
        await pause(2000, ctx.signal);
      }
    }
    return false;
  }
  // Another tab changed this chat. Shows its version and puts the unsent message back in the
  // composer. False when the latest version cannot be read.
  async function catchUp(message) {
    const asked = doc.messages.filter((m) => m !== message);
    const unsent = asked.length > stored ? asked.at(-1).content : null;
    let latest;
    try {
      latest = await api(ownPath(), { signal });
    } catch {
      return false;
    }
    doc.messages = latest.messages;
    synced();
    if (unsent && !input.value.trim() && !attachments.length) {
      input.value = textContent(unsent);
      attachments = (Array.isArray(unsent) ? unsent : [])
        .filter((part) => part.type === 'image_url')
        .map((part, i) => ({ name: 'Gambar ' + (i + 1), data: part.image_url.url }));
      rememberDraft();
      resizeInput();
      drawAttachments();
    }
    notify(
      'Percakapan ini berubah di tab lain. Versi terbaru sudah dimuat.' +
        (unsent ? ' Pesan Anda belum terkirim dan masih ada di kolom tulis.' : ''),
      true
    );
    if (latest.answering) await follow(latest.answering);
    return true;
  }
  async function submit() {
    if (busy) return;
    if (voice.active()) throw new Error('Hentikan dikte sebelum mengirim.');
    if (classifyImage && !attachments.length) throw new Error('Lampirkan satu gambar untuk diklasifikasikan.');
    if (loadingImages) throw new Error('Tunggu hingga gambar selesai dimuat.');
    const text = input.value.trim();
    if (!text && !attachments.length) {
      input.focus();
      return;
    }
    targetModel();
    const next = [...doc.messages, { role: 'user', content: chatContent(text, attachments) }];
    await prepare(next);
    if (signal.aborted) return;
    doc.messages = next;
    if (!doc.id) doc.title = (text || 'Percakapan gambar').slice(0, 70);
    input.value = '';
    resizeInput();
    attachments = [];
    rememberDraft();
    drawAttachments();
    await generate();
  }
  input.addEventListener('keydown', (e) => {
    if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) {
      e.preventDefault();
      guarded(submit);
    }
  });
  const settingsButton = button(
    'Parameter',
    'settings',
    () =>
      settings(doc.params, async (data) => {
        doc.params = data;
        if (doc.id) await save(doc, scope, ['params']);
        notify('Parameter disimpan.');
      }),
    'chat-settings'
  );
  function exportChat(asJson) {
    const md = doc.messages
      .map(
        (m) =>
          '## ' +
          (m.role === 'user' ? 'Anda' : m.model || 'Model') +
          '\n\n' +
          textContent(m.content)
      )
      .join('\n\n');
    download(
      'percakapan.' + (asJson ? 'json' : 'md'),
      asJson ? JSON.stringify(doc, null, 2) : '# ' + doc.title + '\n\n' + md,
      asJson ? 'application/json' : 'text/markdown'
    );
  }
  function actions() {
    const title = el('input', { value: doc.title, required: true, maxlength: 200 });
    const form = el(
      'form',
      { class: 'stack' },
      field('Judul percakapan', title),
      el('button', { type: 'submit', class: 'btn' }, 'Simpan judul')
    );
    const pin = button(
      doc.pinned ? 'Lepas sematan' : 'Sematkan di atas',
      'pin',
      () =>
        guarded(async () => {
          const pinned = !doc.pinned;
          await save({ id: doc.id, pinned }, scope, ['pinned']);
          doc.pinned = pinned;
          modal.close();
          await ctx.refreshHistory();
          notify(pinned ? 'Percakapan disematkan.' : 'Sematan dilepas.');
        })
    );
    const modal = dialog(
      'Kelola percakapan',
      form,
      el('hr'),
      group(
        doc.id ? pin : null,
        button('Ekspor JSON', 'export', () => exportChat(true)),
        button('Ekspor Markdown', 'export', () => exportChat(false))
      ),
      doc.id
        ? button(
            'Hapus percakapan',
            'trash',
            () =>
              guarded(async () => {
                if (!confirm('Hapus percakapan ini secara permanen?')) return;
                await api('/conversations/' + idPath(doc.id) + scope, { method: 'DELETE' });
                discardChatDraft(draftKey());
                modal.close();
                await ctx.refreshHistory();
                location.hash = ctx.chatRoot;
              }),
            'danger'
          )
        : null
    );
    form.onsubmit = (e) => {
      e.preventDefault();
      guarded(async () => {
        doc.title = title.value.trim() || 'Percakapan';
        if (doc.id) await save(doc, scope, ['title']);
        await ctx.refreshHistory();
        modal.close();
      });
    };
  }
  const more = button('Kelola percakapan', null, actions, 'icon-only chat-more');
  more.append(el('span', { 'aria-hidden': 'true' }, '•••'));
  const composer = el(
    'div',
    { class: 'chat-composer' },
    attached,
    input,
    voice.status,
    el('div', { class: 'chat-compose-actions' }, group(file, attach, voice.button, status), group(keyHint, send))
  );
  const lock = el('div', { class: 'chat-lock', hidden: true });
  const full = el('div', { class: 'chat-lock chat-full', hidden: true });
  view.replaceChildren(
    el(
      'section',
      { class: 'chat-room', 'aria-label': 'Ruang percakapan' },
      el('header', { class: 'chat-toolbar' },
        el('div', { class: 'chat-id' }, el('h1', {}, vm ? vm.name : 'Chat provider'),
          el('p', {}, vm ? vm.project + ' · ' + vm.zone : 'Percakapan dengan provider eksternal')), vm
        ? el('div', { class: 'vm-chat-model' }, el('small', {}, locked() ? 'VM belum siap' : 'Model VM'), el('strong', { title: vm.model }, vm.model))
        : picker.view, group(singleInput ? null : settingsButton, more)),
      stage,
      el('div', { class: 'chat-composer-wrap' }, full, composer, lock)
    )
  );
  setBusy(false);
  drawAttachments();
  resizeInput();
  drawLock();
  if (doc.messages.length) stage.scrollTop = stage.scrollHeight;
  if (existing?.answering) {
    const { answering: message } = existing;
    delete doc.answering;
    follow(message).finally(settle);
  }
}
