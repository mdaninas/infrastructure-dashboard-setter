import {
  api,
  el,
  icon,
  button,
  group,
  panel,
  heading,
  gauge,
  field,
  dialog,
  num,
  mark,
  guarded,
  notify,
  idPath,
  empty,
  httpLink
} from '../ui.js';
import { clearCatalog } from '../models.js';
import { cloudModels, useCloudModel } from './cloud.js';
import { computeModels } from './compute.js';
import { specsPanel } from './specs.js';

// The built-in Hugging Face entry stays out of the way until HF_TOKEN or a saved token makes it usable.
const visibleProviders = async (ctx) =>
  (await ctx.fetchProviders()).filter((p) => p.id !== 'huggingface' || p.has_key || p.enabled);

export async function providerPage(view, ctx) {
  let rows = await visibleProviders(ctx);
  const cards = el('div', { class: 'provider-grid' });
  async function refresh() {
    clearCatalog();
    rows = await visibleProviders(ctx);
    paint();
  }
  function tokenLink() {
    return el('a', {
      class: 'token-link', href: 'https://huggingface.co/settings/tokens',
      target: '_blank', rel: 'noopener noreferrer'
    }, 'Buat token Hugging Face', icon('external', 13));
  }
  function editor(p) {
    const name = el('input', {
      required: true,
      value: p?.name || '',
      placeholder: 'Nama provider'
    });
    const url = el('input', {
      type: 'url',
      required: true,
      value: p?.base_url || '',
      placeholder: 'https://model.example.org/v1',
      readOnly: !!p?.builtin
    });
    const key = el('input', {
      type: 'password',
      autocomplete: 'new-password',
      placeholder: p?.has_key ? 'Biarkan kosong untuk mempertahankan key' : 'Opsional'
    });
    const clear = el('input', { type: 'checkbox' });
    const models = el('textarea', { rows: 3, value: (p?.models || []).join('\n'), class: 'mono' });
    const enabled = el('input', { type: 'checkbox', checked: p?.enabled ?? true });
    const usage = el('input', { type: 'checkbox', checked: p?.use_stream_usage ?? true });
    const headers = el('textarea', { rows: 2, placeholder: '{}', class: 'mono' });
    const submit = el('button', { type: 'submit', class: 'btn primary' }, 'Simpan provider');
    const form = el(
      'form',
      { class: 'stack' },
      field('Nama', name),
      field(
        'Base URL',
        url,
        p?.builtin ? 'Diatur melalui environment server.' : 'Sertakan prefiks API, misalnya /v1.'
      ),
      field(p?.id === 'huggingface' ? 'Token Hugging Face' : 'API key', key),
      p?.id === 'huggingface' ? tokenLink() : null,
      p?.has_key ? el('label', { class: 'check' }, clear, 'Hapus API key yang disimpan') : null,
      field('ID model manual (satu per baris)', models),
      el('label', { class: 'check' }, enabled, 'Provider aktif'),
      el(
        'details',
        {},
        el('summary', {}, 'Opsi lanjutan'),
        el(
          'div',
          { class: 'stack' },
          el('label', { class: 'check' }, usage, 'Minta penggunaan token saat streaming'),
          field(
            'Ganti header tambahan (JSON)',
            headers,
            'Kosongkan untuk mempertahankan konfigurasi.'
          )
        )
      ),
      submit
    );
    const modal = dialog(p ? 'Edit provider' : 'Tambah provider', form);
    form.onsubmit = (e) => {
      e.preventDefault();
      guarded(async () => {
        const body = {
          name: name.value,
          base_url: url.value.trim(),
          models: models.value
            .split(/[,\n]/)
            .map((m) => m.trim())
            .filter(Boolean),
          enabled: enabled.checked,
          use_stream_usage: usage.checked
        };
        if (key.value || clear.checked) body.api_key = clear.checked ? '' : key.value;
        if (headers.value.trim()) {
          try {
            body.extra_headers = JSON.parse(headers.value);
          } catch {
            throw new Error('Header tambahan harus berupa objek JSON.');
          }
        }
        submit.disabled = true;
        try {
          await api('/providers' + (p ? '/' + idPath(p.id) : ''), {
            method: p ? 'PUT' : 'POST',
            body
          });
          modal.close();
          await refresh();
          notify('Provider disimpan.');
        } finally {
          submit.disabled = false;
        }
      });
    };
  }
  function paint() {
    cards.replaceChildren(
      ...rows.map((p) => {
        const info = el('p', { class: 'provider-test', 'aria-live': 'polite' });
        const test = button(
          'Tes koneksi',
          'play',
          () =>
            guarded(async () => {
              test.disabled = true;
              info.textContent = 'Memeriksa koneksi…';
              try {
                const r = await api('/providers/' + idPath(p.id) + '/test', {
                  method: 'POST',
                  body: {},
                  signal: ctx.signal
                });
                info.className = 'provider-test ' + (r.ok ? 'success-text' : 'inline-error');
                info.textContent = r.ok
                  ? 'Terhubung · ' + r.remote_count + ' model ditemukan'
                  : r.error || 'Koneksi gagal.';
              } catch (err) {
                info.className = 'provider-test inline-error';
                info.textContent = err.message;
              } finally {
                test.disabled = false;
              }
            }),
          'small'
        );
        const controls = group();
        if (p.managed) {
          if (p.ready && p.models.length)
            controls.append(button('Pakai di Chat', 'chat', () => useCloudModel(p.id, p.models[0]), 'small primary'));
          controls.append(el('a', { class: 'btn small', href: '#llm' }, icon('server', 15), 'Kelola deployment'));
        } else if (!p.enabled) {
          const enable = button('Aktifkan', 'plus', () => guarded(async () => {
            enable.disabled = true;
            try {
              await api('/providers/' + idPath(p.id), { method: 'PUT', body: { enabled: true } });
              await refresh();
              notify(p.name + ' aktif.');
            } finally {
              enable.disabled = false;
            }
          }), 'small');
          controls.append(enable);
        }
        if (!p.managed && p.ready) controls.append(button('Buka Chat', 'chat', () => useCloudModel(p.id, p.models[0] || ''), 'small'));
        controls.append(test);
        if (!p.managed) controls.append(button('Edit', 'edit', () => editor(p), 'small'));
        if (!p.builtin && !p.managed)
          controls.append(
            button(
              'Hapus provider',
              'trash',
              () =>
                guarded(async () => {
                  if (!confirm('Hapus provider ' + p.name + '?')) return;
                  await api('/providers/' + idPath(p.id), { method: 'DELETE' });
                  await refresh();
                }),
              'icon-only quiet small'
            )
          );
        return el(
          'article',
          { class: 'panel provider-card' },
          el(
            'div',
            { class: 'provider-heading' },
            el('span', { class: 'provider-mark', 'aria-hidden': 'true' },
              p.id === 'huggingface' ? 'HF' : icon('server', 20)),
            el('h2', {}, p.name),
            el(
              'span',
              { class: 'provider-state', 'data-active': String(p.ready) },
              p.ready ? 'Aktif' : p.enabled ? 'Butuh API key' : 'Nonaktif'
            )
          ),
          el('code', { class: 'url-line' }, p.base_url),
          el(
            'dl',
            { class: 'facts' },
            el('dt', {}, p.managed ? 'Model deployment' : 'Model manual'),
            el('dd', {}, p.models.length),
            el('dt', {}, p.managed ? 'Autentikasi' : 'API key'),
            el('dd', {}, p.managed ? 'Google Cloud IAM' : p.has_key ? p.key_hint || 'Tersedia' : 'Belum diisi')
          ),
          controls,
          info
        );
      })
    );
    if (!rows.length) cards.append(empty('Belum ada provider.'));
  }
  paint();
  view.replaceChildren(
    heading(
      'Provider',
      'Kelola koneksi ke server model yang kompatibel dengan OpenAI.',
      el('a', { class: 'btn primary', href: '#llm' }, icon('server', 17), 'Deploy model ke GCP'),
      button('Tambah provider', 'plus', () => editor())
    ),
    cards
  );
}
export function llmPage(view, ctx) {
  view.replaceChildren(
    heading('LLM VM', 'Buat VM yang langsung menjalankan model, lalu buka chat dari sini.'),
    specsPanel(ctx, ctx.id === 'specs'),
    computeModels(ctx),
    cloudModels(ctx)
  );
}

export async function serverPage(view, ctx) {
  const [system, vm] = await Promise.all([
    api('/system', { signal: ctx.signal }),
    api('/vm', { signal: ctx.signal })
  ]);
  if (ctx.signal.aborted) return;
  const resources = el('section', { class: 'gauges', 'aria-label': 'Resource server dashboard' }),
    vmInfo = el('div', { class: 'stack' });
  let current = vm,
    refreshing = false;
  const enabled = el('input', { type: 'checkbox', checked: vm.autostop.enabled });
  const mins = el('input', {
    type: 'number',
    min: 1,
    max: 10080,
    value: vm.autostop.idle_minutes,
    required: true
  });
  const idleState = el('p', { class: 'muted', 'aria-live': 'polite' });
  const keep = button('Tetap hidupkan', 'clock', () =>
    guarded(async () => {
      const s = await api('/vm/keepalive', { method: 'POST', body: {} });
      current = { ...current, autostop: s };
      drawVm(current);
      notify('Waktu idle direset.');
    })
  );
  const stop = button(
    'Matikan VM',
    'power',
    () => {
      const confirmText = el('input', {
        required: true,
        autocomplete: 'off',
        placeholder: 'STOP',
        pattern: 'STOP'
      });
      const submit = el('button', { type: 'submit', class: 'btn danger' }, 'Matikan VM');
      const form = el(
        'form',
        { class: 'stack' },
        el(
          'p',
          {},
          'Dashboard akan ikut berhenti. Gunakan Starter atau konsol GCP untuk menyalakannya kembali.'
        ),
        field('Ketik STOP untuk melanjutkan', confirmText),
        submit
      );
      const modal = dialog('Matikan VM ' + (current.name || '') + '?', form);
      form.onsubmit = (e) => {
        e.preventDefault();
        guarded(async () => {
          submit.disabled = true;
          try {
            const result = await api('/vm/stop', {
              method: 'POST',
              body: { confirm: confirmText.value }
            });
            if (!result.ok) throw new Error(result.error || 'Gagal mematikan VM.');
            modal.close();
            notify(result.message || 'Permintaan stop diterima.');
            drawVm({ ...current, status: 'STOPPING' });
          } finally {
            submit.disabled = false;
          }
        });
      };
    },
    'danger'
  );
  const submit = el('button', { type: 'submit', class: 'btn' }, 'Simpan auto-stop');
  function drawVm(value) {
    current = value;
    ctx.renderVm(value);
    const facts = el('dl', { class: 'facts' });
    const data = [
      ['Instance', value.name],
      ['Proyek', value.project],
      ['Zona', value.zone],
      ['Mesin', value.machine_type],
      ['IP eksternal', value.external_ip],
      ['GPU', (value.gpus || []).join(', ')]
    ];
    for (const [name, val] of data) if (val) facts.append(el('dt', {}, name), el('dd', {}, val));
    const auto = value.autostop;
    idleState.textContent =
      auto.last_error ||
      'Idle ' +
        Math.floor(auto.idle_seconds / 60) +
        ' menit' +
        (auto.enabled && value.power_enabled
          ? ' · Auto-stop dalam ' + Math.ceil(auto.seconds_until_stop / 60) + ' menit'
          : '');
    const available = value.on_gce && value.power_enabled;
    stop.disabled = !available || value.status !== 'RUNNING';
    keep.disabled = !available;
    submit.disabled = !available;
    mins.disabled = !available;
    enabled.disabled = !available;
    const link = httpLink(value.starter_url, 'Buka halaman Starter');
    vmInfo.replaceChildren(
      ...[
        el(
          'div',
          { class: 'section-head' },
          el('h2', {}, value.fake ? 'Compute Engine · Simulasi' : 'Compute Engine'),
          mark(value.cloud_shell ? 'Cloud Shell' : value.on_gce ? value.status : 'Server lokal')
        ),
        value.on_gce ? facts : el('a', { href: '#instances' }, 'Lihat daftar VM Compute Engine'),
        value.on_gce && !value.power_enabled
          ? el('p', { class: 'muted' }, 'Kontrol daya dinonaktifkan di server.')
          : null,
        value.api_error ? el('p', { class: 'inline-error' }, value.api_error) : null,
        group(stop, link)
      ].filter((node) => node != null)
    );
  }
  function drawSystem(s) {
    resources.replaceChildren(
      gauge('CPU', s.cpu_percent, s.cpu_count + ' CPU logis'),
      gauge('Memori', s.mem_percent, num(s.mem_used_gb) + ' / ' + num(s.mem_total_gb) + ' GB'),
      gauge('Disk data', s.disk_percent, num(s.disk_used_gb) + ' / ' + num(s.disk_total_gb) + ' GB'),
      ...(s.gpus.length
        ? s.gpus.map((g) => gauge(g.name, g.util, num(g.mem_used_mb) + ' / ' + num(g.mem_total_mb) + ' MB · ' +
          num(g.temp_c) + ' °C · ' + num(g.power_w) + ' W'))
        : [gauge('GPU', null, 'Tidak terdeteksi')])
    );
  }
  async function refresh() {
    if (refreshing) return;
    refreshing = true;
    try {
      const [s, v] = await Promise.all([
        api('/system', { signal: ctx.signal }),
        api('/vm', { signal: ctx.signal })
      ]);
      if (!ctx.signal.aborted) {
        drawSystem(s);
        drawVm(v);
      }
    } finally {
      refreshing = false;
    }
  }
  const autoForm = el(
    'form',
    {
      class: 'stack',
      onsubmit: (e) => {
        e.preventDefault();
        guarded(async () => {
          const s = await api('/vm/autostop', {
            method: 'PUT',
            body: { enabled: enabled.checked, idle_minutes: mins.valueAsNumber }
          });
          drawVm({ ...current, autostop: s });
          notify('Auto-stop disimpan.');
        });
      }
    },
    el('label', { class: 'check' }, enabled, 'Matikan VM secara otomatis saat idle'),
    field('Batas idle (menit)', mins),
    idleState,
    group(submit, keep)
  );
  view.replaceChildren(
    heading(
      'Server',
      'Pantau server yang menjalankan dashboard ini dan atur kapan VM-nya mati.',
      button('Segarkan', 'refresh', () => guarded(refresh))
    ),
    resources,
    el(
      'div',
      { class: 'server-grid' },
      el('section', { class: 'panel' }, vmInfo),
      panel('Auto-stop', autoForm)
    )
  );
  drawSystem(system);
  drawVm(vm);
  const interval = setInterval(() => guarded(refresh), 15000);
  ctx.signal.addEventListener('abort', () => clearInterval(interval), { once: true });
}
