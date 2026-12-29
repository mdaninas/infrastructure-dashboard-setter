import { test } from 'node:test';
import assert from 'node:assert/strict';
import { insertSpeech, wav } from '../static/js/speech.js';
import { allowsChatImages, chatContent, chatLock, nearlyFull, seenOf } from '../static/js/pages/chat.js';
import { apiExamples, contextOf, idleText, limitText, recommend, runningCost, stopTime, vmCost, vmPricing, readyToDeploy, needsCpuAlternative, modelRuntime, memoryFit, gpuFits } from '../static/js/pages/compute.js';
import { sshCommand } from '../static/js/pages/native.js';
import { restoreBody, restoreSummary } from '../static/js/pages/backup.js';
import { fitMessages, fitSize } from '../static/js/images.js';
import { settledLength } from '../static/js/models.js';
import { releaseText } from '../static/js/pages/release.js';
import { finished } from '../static/js/alerts.js';
import { scriptLines, zoneChoices } from '../static/js/pages/compute.js';
import { canRequestBoth, quotaReason, quotaWarning, requestTarget, syncRequest } from '../static/js/pages/gpu-quota.js';
import { ceiling, newest, rate, segments } from '../static/js/chart.js';
import { example, estimate, loadModel, modelId, profileFromHub } from '../static/js/infra.js';

const base = { ...example, bits: 16, tokens: 8192, parallel: 1, capacity: 24, reserve: 15 };
test('dictation replaces the selected text, preserves the rest and triggers draft saving', () => {
  const events = [];
  const input = {
    value: 'ini[pilih]saya', selectionStart: 3, selectionEnd: 10,
    setRangeText(text, start, end) { this.value = this.value.slice(0, start) + text + this.value.slice(end); },
    dispatchEvent(event) { events.push(event.type); }
  };
  insertSpeech(input, ' pesan ');
  insertSpeech(input, ' ');
  assert.equal(input.value, 'ini pesan saya');
  assert.deepEqual(events, ['input']);
});
test('Whisper recording uses mono 16 kHz PCM with bounded samples', () => {
  const buffer = wav([-2, 0.5, 2]);
  const data = new DataView(buffer);
  assert.equal(Buffer.from(buffer, 0, 4).toString(), 'RIFF');
  assert.equal(data.getUint16(22, true), 1);
  assert.equal(data.getUint32(24, true), 16000);
  assert.equal(data.getUint32(40, true), 6);
  assert.deepEqual([44,46,48].map(offset => data.getInt16(offset, true)), [-32768,16384,32767]);
});
test('recommend a compatible GPU for larger models with regional and CPU overrides', () => {
  const cpu = { gpu: '', zones: ['asia-southeast2-a'], rate: 0.09 };
  const t4 = { gpu: 'T4', zones: ['asia-southeast2-b'], rate: 0.6 };
  const l4 = { gpu: 'L4', zones: ['asia-southeast1-b'], rate: 0.87 };
  const plan = { format: 'GGUF', weights: 4, options: [cpu,t4,l4] };
  assert.equal(recommend(plan), t4);
  assert.equal(recommend(plan, 'gpu', 'asia-southeast1'), l4);
  assert.equal(recommend(plan, 'cpu'), cpu);
  assert.equal(recommend({ ...plan, weights: 1 }), cpu);
  assert.equal(recommend({ ...plan, format:'Safetensors', weights:1, options:[l4] }), l4);
  const price = vmCost(t4, 60);
  assert.equal(price.hourly, t4.rate + 0.005 + price.diskMonth / 730);
  assert.ok(vmCost(t4, 80).hourly > price.hourly);
});
test('a chat warns before the model context is full', () => {
  const said = (prompt_tokens, completion_tokens) => [{ role: 'user' }, { role: 'assistant', metrics: { prompt_tokens, completion_tokens } }];
  assert.equal(nearlyFull(said(1500, 200), 2048), 1700);
  assert.equal(nearlyFull(said(1000, 200), 2048), null);
  assert.equal(nearlyFull(said(1700, 200), 0), null); // Providers do not report their limit.
  assert.equal(nearlyFull(said(null, 1900), 2048), null);
  assert.equal(nearlyFull([], 2048), null);
  assert.equal(contextOf({ task: 'chat', context: 8192 }), 8192);
  assert.deepEqual(['chat', 'vision', 'speech'].map(task => contextOf({ task, context: 0 })), [2048, 4096, 0]);
  assert.deepEqual([0, 1800, 3600, 5400].map(idleText), ['', '30 menit', '1 jam', '90 menit']);
});
test('memory fit compares the planned need with the chosen machine and every GPU', () => {
  const l4 = { gpu: 'NVIDIA L4', vram: 24, ram: 32 }, cpu = { gpu: '', vram: 0, ram: 32 };
  const plan = { vram: 18, ram: 20, options: [l4, { gpu: 'NVIDIA A100', vram: 40, ram: 85 }] };
  assert.deepEqual(memoryFit(plan, l4), { need: 18, have: 24, unit: 'VRAM', spare: 6, fits: true });
  assert.deepEqual(memoryFit(plan, cpu), { need: 20, have: 32, unit: 'RAM', spare: 12, fits: true });
  assert.equal(memoryFit({ ...plan, vram: 30 }, l4).fits, false);
  assert.deepEqual(gpuFits(plan).map(g => g.state), ['Kurang', 'Cukup', 'Cukup']);
  assert.equal(gpuFits({ ...plan, vram: 8 })[0].state, 'Tidak didukung'); // Safetensors need 24 GiB.
});
test('automatic CPU alternatives require verified zero remaining quota on a GPU', () => {
  const gpu = { gpu: 'NVIDIA L4' };
  const zero = { quota: { remaining: 0 } };
  assert.ok(needsCpuAlternative(gpu, { ...zero, price_error: 'Cloud Billing disabled' }));
  for (const check of [null, {}, { quota: { remaining: null } }, { quota: { remaining: 1 } },
    { ...zero, quota_error: '403' }]) assert.equal(needsCpuAlternative(gpu, check), false);
  assert.equal(needsCpuAlternative({ gpu: '' }, zero), false);
});
test('GGUF CPU plans scale cores with weight size and retain compatible regional choices', () => {
  const options = ['asia-southeast2', 'asia-southeast1'].flatMap(region =>
    [2,4,8,16].map(cpu => ({ gpu:'', cpu, ram:4*cpu, zones:[region + '-a'] })));
  const region = 'asia-southeast1';
  for (const [weights, cores] of [[1,2], [2,4], [4.64,8], [12,16]]) {
    const pick = recommend({format:'GGUF', weights, options}, 'cpu', region);
    assert.equal(pick.cpu, cores);
    assert.deepEqual(pick.zones, [region + '-a']);
  }
  assert.equal(recommend({format:'GGUF', weights:4, options}, 'cpu', 'other'), undefined);
});
test('GGUF vision uses llama.cpp and only image-capable VM tasks accept attachments', () => {
  const vision = { format: 'GGUF', task: 'vision', projector: 'mmproj-F16.gguf' };
  assert.equal(modelRuntime(vision), 'llama.cpp');
  assert.equal(modelRuntime({ format: 'GGUF', task: 'chat' }), 'Ollama');
  assert.equal(modelRuntime({ format: 'Safetensors', task: 'vision' }), 'vLLM');
  assert.ok(allowsChatImages(vision));
  assert.ok(allowsChatImages({ task: 'image-classification' }));
  assert.ok(allowsChatImages(null)); // External providers use their own model picker.
  for (const task of ['chat', 'embedding', 'seq2seq', 'classification', 'speech', undefined])
    assert.equal(allowsChatImages({ task }), false);
});
test('chat sends pasted images as inline OpenAI image parts with or without a prompt', () => {
  const image = { name: 'screenshot.png', data: 'data:image/png;base64,iVBORw0KGgo=' };
  const part = { type: 'image_url', image_url: { url: image.data } };
  assert.deepEqual(chatContent('Baca teksnya', [image]), [{ type: 'text', text: 'Baca teksnya' }, part]);
  assert.deepEqual(chatContent('', [image]), [part]);
  assert.equal(chatContent('Halo', []), 'Halo');
});
test('chat stays closed until a provider or VM can answer', () => {
  const waiting = { enabled: true, ready: false }; // Enabled without the API key it needs.
  const ready = { enabled: true, ready: true };
  assert.equal(chatLock({ providers: [] }), 'none');
  assert.equal(chatLock({ providers: [waiting, { enabled: false, ready: false }] }), 'none');
  assert.equal(chatLock({ providers: [waiting, ready] }), null);
  assert.equal(chatLock({ providers: [ready], offline: true }), 'offline');
  for (const status of ['creating', 'downloading', 'checking', 'stopping', 'stopped', 'failed'])
    assert.equal(chatLock({ vm: { status }, providers: [ready] }), 'vm');
  assert.equal(chatLock({ vm: { status: 'ready' } }), null);
});
test('GGUF CPU deployment can use local machine, disk and IPv4 rates when GCP pricing fails', () => {
  const cpu = { machine: 'e2-standard-8', gpu: '', zones: ['asia-southeast1-a'], rate: 0.0827 * 4 };
  const check = { price_error: 'Cloud Billing API disabled (403)', rates: null, can_enable: true };
  assert.equal(vmPricing(cpu, check, 'GGUF'), 'local');
  assert.ok(readyToDeploy(cpu, check, null, 'GGUF'));
  assert.ok(readyToDeploy(cpu, { price_error: 'SKU unavailable' }, { allowed: true }, 'GGUF'));
  assert.equal(readyToDeploy(cpu, check, { allowed: false }, 'GGUF'), false);
  const price = vmCost(cpu, 40);
  assert.equal(price.hourly.toFixed(3), '0.343');
  assert.equal(price.diskMonth.toFixed(2), '5.60');
  assert.ok(vmCost(cpu, 80).hourly > price.hourly);
  assert.equal(vmCost({ ...cpu, zones: ['us-central1-a'] }, 40).diskMonth, 4);
  const rates = { compute: 0.22, disk: 0.13, ipv4: 0.004, gpu: 0 };
  assert.equal(vmPricing(cpu, { rates }, 'GGUF'), 'gcp');
  assert.equal(vmCost(cpu, 40, rates).hourly, 0.22 + 0.004 + 5.2 / 730);
});
test('local estimates never bypass missing checks, project errors or GPU requirements', () => {
  const cpu = { machine: 'e2-standard-8', gpu: '', rate: 0.331 };
  const failed = { rates: null, price_error: '403' };
  for (const check of [null, {}, { error: 'project changed' }, { ...failed, error: 'session expired' },
    { ...failed, quota_error: 'failed' }]) {
    assert.equal(readyToDeploy(cpu, check, null, 'GGUF'), false);
  }
  for (const rate of [undefined, 0, -1, Infinity, NaN]) {
    assert.equal(readyToDeploy({ ...cpu, rate }, failed, null, 'GGUF'), false);
  }
  assert.equal(readyToDeploy(cpu, failed, null, 'Safetensors'), false);
  assert.equal(readyToDeploy({ ...cpu, gpu: 'NVIDIA T4' }, { ...failed, quota: { remaining: 1 } }, null, 'GGUF'), false);
});
test('plain CPU VMs can use local rates while GPUs still need verified prices and quota', () => {
  const failed = { rates: null, price_error: '403' };
  const micro = { machine: 'e2-micro', gpu: '', rate: 0.0113 };
  assert.equal(vmPricing(micro, failed, 'native'), 'local');
  assert.ok(readyToDeploy(micro, failed, null, 'native'));
  assert.equal(readyToDeploy(micro, { error: 'project changed' }, null, 'native'), false);
  assert.equal(readyToDeploy({ ...micro, gpu: 'NVIDIA T4' }, { ...failed, quota: { remaining: 1 } }, null, 'native'), false);
});
test('plain VMs connect over SSH through IAP and quota requests do not mention a model', () => {
  assert.equal(sshCommand({ name: 'web', project: 'demo-project', zone: 'asia-southeast2-a' }),
    'gcloud compute ssh web --project=demo-project --zone=asia-southeast2-a --tunnel-through-iap');
  const text = quotaReason({ machine: 'g2-standard-4', gpu: 'NVIDIA L4', region: 'us-central1' }, { global: 1 });
  assert.match(text, /workload GPU pada VM g2-standard-4/);
  assert.doesNotMatch(text, /model|undefined/);
});
test('cloud prices replace every local rate and GPU checks fail closed', () => {
  const machine = { gpu: 'NVIDIA L4', rate: 99 };
  const rates = { compute: 0.2, gpu: 0.7, disk: 0.13, ipv4: 0.004 };
  const price = vmCost(machine, 100, rates);
  assert.equal(price.diskMonth, 13);
  assert.equal(price.hourly, 0.2 + 0.7 + 0.004 + 13 / 730);
  assert.equal(readyToDeploy(machine), false);
  assert.equal(readyToDeploy(machine, { rates }), false);
  assert.equal(readyToDeploy(machine, { rates, quota: { remaining: 0 } }), false);
  assert.equal(readyToDeploy(machine, { quota: { remaining: 1 } }), false);
  assert.equal(readyToDeploy(machine, { rates, quota: { remaining: 1 } }), true);
  assert.equal(readyToDeploy(machine, { rates, quota: { remaining: 1 } }, {allowed:false}), false);
  assert.equal(readyToDeploy(machine, { rates, quota: { remaining: 1 } }, {allowed:true}), true);
  assert.equal(readyToDeploy({ gpu: '' }, { rates }, {allowed:false}), false);
  assert.equal(readyToDeploy({ gpu: '' }, { rates }), true);
});
test('GPU warnings identify zero limits, existing usage, and both scopes', () => {
  const zero = { limit: 0, usage: 0, remaining: 0 };
  const full = { limit: 2, usage: 2, remaining: 0 };
  const free = { limit: 2, usage: 1, remaining: 1 };
  assert.match(quotaWarning({ global: zero, regional: zero }), /global dan regional masih nol/);
  assert.match(quotaWarning({ global: free, regional: full }), /regional belum cukup/);
  assert.match(quotaWarning({ global: zero, regional: free }), /global masih nol/);
  assert.equal(quotaWarning({ global: free, regional: free }), '');
});
test('request targets are absolute, bounded, and suppressed during review or quota propagation', () => {
  const empty = { limit: 0, usage: 0, remaining: 0, request: null, blocked: null };
  assert.equal(requestTarget(empty), 1);
  assert.equal(requestTarget({ ...empty, limit: 3, usage: 3 }), 4);
  assert.equal(requestTarget({ ...empty, limit: 2147483647 }), null);
  assert.equal(requestTarget({ ...empty, blocked: 'Akses belum tersedia.' }), null);
  for (const status of ['partial', 'denied', 'closed']) {
    assert.equal(requestTarget({ ...empty, request: { status, granted: 0 } }), 1);
  }
  for (const request of [{ status: 'pending', requested: 1 }, { status: 'approved', granted: 1 },
    { status: 'approved', granted: -1 }]) {
    assert.equal(requestTarget({ ...empty, request }), null);
    assert.equal(readyToDeploy({ gpu: 'NVIDIA L4' }, { rates: {}, quota: { ...empty, request } }), false);
  }
});
test('combined GPU increases require two missing and adjustable limits', () => {
  const full = { limit: 3, usage: 3, remaining: 0 };
  const zero = { limit: 0, usage: 0, remaining: 0 };
  assert.ok(canRequestBoth({ global: full, regional: zero }));
  for (const item of [{ remaining: 1 }, { blocked: 'Not eligible' },
    { request: { status: 'pending' } }, { request: { granted: 1 } }]) {
    assert.equal(canRequestBoth({ global: { ...zero, ...item }, regional: full }), false);
    assert.equal(canRequestBoth({ global: full, regional: { ...zero, ...item } }), false);
  }
});
test('GPU justification follows the model, task and separate target limits without credentials', () => {
  const vm = { model: 'google/gemma-4-E4B-it', task: 'Chat multimodal', vram: 20, machine: 'g2-standard-8',
    gpu: 'NVIDIA L4', region: 'asia-southeast1', account: 'private@example.org', source: 'private-url' };
  const text = quotaReason(vm, { global: 4, regional: 1 });
  for (const phrase of [vm.model, vm.machine, vm.gpu, vm.region, '20 GiB', 'chat multimodal', 'global menjadi 4',
    'asia-southeast1 menjadi 1']) assert.ok(text.includes(phrase), phrase);
  assert.doesNotMatch(text, /private|undefined/);
  const speech = quotaReason({ ...vm, model: 'openai/whisper-small', task: 'Transkripsi suara' }, { regional: 2 });
  assert.match(speech, /openai\/whisper-small untuk transkripsi suara/);
  assert.doesNotMatch(speech, /global|gemma/i);
});
test('GPU status refresh preserves a new submission until the list catches up', () => {
  const pending = { status: 'pending', updated_at: '2026-04-20T15:30:00Z' };
  const old = { status: 'denied', updated_at: '2026-04-19T07:20:00Z' };
  const approved = { status: 'approved', updated_at: '2026-04-21T07:20:00Z' };
  assert.equal(syncRequest(null, pending), pending);
  assert.equal(syncRequest(old, pending), pending);
  assert.equal(syncRequest(approved, pending), approved);
  assert.equal(syncRequest(approved), approved);
});
test('accepts model IDs and page links, rejects other destinations', () => {
  assert.equal(modelId('https://huggingface.co/' + example.id + '/'), example.id);
  assert.equal(modelId('Qwen/Qwen2.5-0.5B-Instruct'), 'Qwen/Qwen2.5-0.5B-Instruct');
  for (const value of ['a/..', 'foo', 'https://evil.test/x', 'foo/bar?token=x', 'a/b/c'])
    assert.throws(() => modelId(value));
});
test('MoE counts all resident weights and limits only local attention', () => {
  const result = estimate(base);
  assert.equal(result.weights, 25805936206 * 2 / 1024 ** 3);
  assert.equal(result.kv, (5 * 2 * 512 * 8192 + 25 * 8 * 256 * 1024) * 4 / 1024 ** 3);
  assert.equal(result.fits, false);
  assert.equal(estimate({ ...base, bits: 4 }).fits, true);
  const parallel = estimate({ ...base, parallel: 4 });
  assert.equal(parallel.kv, result.kv * 4);
  assert.equal(parallel.weights, result.weights);
  assert.throws(() => estimate({ ...base, tokens: 262145 }));
});
test('dense grouped-query model infers head dimension and supports CPU planning', () => {
  const model = profileFromHub('a/b', { safetensors: { total: 494032768 } },
    { num_hidden_layers: 24, num_attention_heads: 14, num_key_value_heads: 2, hidden_size: 896,
      use_sliding_window: false, sliding_window: 1024 });
  const result = estimate({ ...base, ...model, tokens: 2048 });
  assert.equal(result.kv, 24 * 2 * 64 * 4 * 2048 / 1024 ** 3);
  assert.equal(result.runtime, 1);
  assert.equal(result.cpuRam, 4);
});
test('manual KV and invalid input', () => {
  const opts = { ...base, cache: null, kvKiB: 128 };
  assert.equal(estimate(opts).kv, 1);
  assert.equal(estimate({ ...opts, capacity: estimate(opts).required }).fits, true);
  for (const change of [{ bits: 5 }, { parallel: 1.5 }, { params: NaN }, { capacity: 0 },
    { kvKiB: undefined }, { reserve: -1 }, { tokens: 0 }])
    assert.throws(() => estimate({ ...opts, ...change }));
});
test('incomplete and packed metadata requires explicit input', () => {
  const packed = profileFromHub('x/y', { safetensors: { total: 123, parameters: { I32: 4 } } });
  assert.equal(packed.params, null);
  assert.equal(packed.cache, null);
  const gguf = profileFromHub('x/y', { gguf: { total: 7000000000, context_length: 4096 } });
  assert.equal(gguf.params, 7);
  assert.equal(gguf.limit, 4096);
});
test('lookup fetches public metadata only and tolerates a gated config', async t => {
  const fetch = t.mock.method(globalThis, 'fetch', async (url, opts) => {
    assert.equal(opts.credentials, 'omit');
    assert.equal(opts.referrerPolicy, 'no-referrer');
    if (url === 'https://huggingface.co/owner/model/raw/main/config.json') return { ok: false };
    assert.equal(url, 'https://huggingface.co/api/models/owner/model?expand=safetensors&expand=gguf');
    return { ok: true, json: () => ({ safetensors: { total: 1000000000 } }) };
  });
  const model = await loadModel('owner/model');
  assert.equal(fetch.mock.callCount(), 2);
  assert.equal(model.params, 1);
  assert.equal(model.cache, null);
  fetch.mock.mockImplementation(async () => ({ ok: false }));
  await assert.rejects(loadModel('owner/absent'), /Metadata/);
});
test('usage charts keep round scales and break the line while a VM is off', () => {
  assert.deepEqual([0, 1000, 1001, 4200, 73].map(ceiling), [1000, 1000, 2000, 5000, 100]);
  assert.equal(rate(1500), '1,5 KB/s');
  assert.equal(rate(2e13), '20.000 GB/s');
  assert.deepEqual(segments([[60, 1], [120, 2], [300, 3]], 60), [[[60, 1], [120, 2]], [[300, 3]]]);
  assert.equal(newest([[60, 5]], 600, 60), 5);
  assert.equal(newest([[60, 5]], 900, 60), null);
  assert.equal(newest([], 900, 60), null);
});
test('inventory cost covers known machines and only the disk while a VM is off', () => {
  const options = [{ machine: 'e2-medium', zones: ['us-central1-a'], rate: 0.0335 },
    { machine: 'n1-standard-4', zones: ['us-central1-a'], rate: 0.54 }];
  const vm = { machine: 'e2-medium', zone: 'us-central1-a', status: 'RUNNING', disk_gb: 73, public_ip: true, gpus: [], spot: false };
  assert.ok(Math.abs(runningCost(vm, options) - (0.0335 + 0.005 + 0.01)) < 1e-9);
  assert.ok(Math.abs(runningCost({ ...vm, public_ip: false }, options) - 0.0435) < 1e-9);
  assert.ok(Math.abs(runningCost({ ...vm, status: 'TERMINATED' }, options) - 0.01) < 1e-9);
  for (const change of [{ machine: 'c4-standard-2' }, { zone: 'europe-west1-b' }, { spot: true }, { machine: 'n1-standard-4' }])
    assert.equal(runningCost({ ...vm, ...change }, options), null);
  assert.ok(runningCost({ ...vm, machine: 'n1-standard-4', gpus: ['1 nvidia-tesla-t4'] }, options) > 0.54);
});
test('automatic stop counts from the last start', () => {
  assert.equal(stopTime('2026-12-22T12:00:00Z', 7200).toISOString(), '2026-12-22T14:00:00.000Z');
  assert.equal(stopTime('2026-12-22T12:00:00Z', 0), null);
  assert.equal(stopTime('', 7200), null);
  assert.equal(limitText(28800), '8 jam');
  assert.equal(limitText(5400), '1,5 jam');
});
test('API examples target the tunnel and the deployed model', () => {
  const row = { name: 'llm-a', zone: 'us-central1-a', project: 'demo', model: 'team/model', task: 'chat' };
  const chat = apiExamples(row, 'secret');
  assert.equal(chat.tunnel, 'gcloud compute start-iap-tunnel llm-a 11435 --local-host-port=localhost:11435 --zone=us-central1-a --project=demo');
  assert.match(chat.python, /api_key="secret"[\s\S]*model="team\/model"/);
  assert.match(apiExamples({ ...row, task: 'speech' }, 'x').python, /audio\.transcriptions/);
});
test('a restore sends the password with the file and reports what changed', async () => {
  const body = Buffer.from(await restoreBody('kata\n"sandi"', new Blob([new Uint8Array([0, 10, 255])])).arrayBuffer());
  const end = body.indexOf(10);
  assert.deepEqual(JSON.parse(body.subarray(0, end)), { password: 'kata\n"sandi"' });
  assert.deepEqual([...body.subarray(end + 1)], [0, 10, 255]);
  const none = { conversations: 0, providers: 0, vms: 0, services: 0, kept: 0, invalid: 0 };
  assert.equal(restoreSummary({ ...none, conversations: 1200, vms: 2 }), 'Dipulihkan: 1.200 percakapan, 2 VM.');
  assert.equal(restoreSummary({ ...none, kept: 3 }), 'Tidak ada data baru di cadangan ini. 3 data sudah ada dan tidak diubah.');
  assert.match(restoreSummary({ ...none, invalid: 1 }), /1 data dilewati/);
});
test('large photos are reduced and an oversized chat is refused before sending', async () => {
  assert.deepEqual(fitSize(4000, 3000), [1600, 1200]);
  assert.deepEqual(fitSize(3000, 6000), [800, 1600]);
  assert.deepEqual(fitSize(640, 480), [640, 480]);
  const photo = size => ({ role: 'user', content: [{ type: 'image_url', image_url: { url: 'data:image/png;base64,' + 'A'.repeat(size) } }] });
  const url = message => message.content[0].image_url.url;
  const messages = [{ role: 'user', content: 'hi' }, photo(400), photo(2 ** 21)];
  const small = url(messages[1]);
  await fitMessages(messages, async blob => { assert.equal(blob.type, 'image/png'); return 'reduced'; });
  assert.equal(url(messages[1]), small);
  assert.equal(url(messages[2]), 'reduced');
  const broken = Array.from({ length: 4 }, () => photo(8 * 2 ** 20));
  await assert.rejects(fitMessages(broken, async () => { throw new Error('unreadable'); }), /terlalu besar/);
});
test('a VM without stock lists zones with prices, and a release tells when it is old', () => {
  const [[id, label]] = zoneChoices({ disk: 50, zones: [{ id: 'asia-southeast1-b', region: 'Singapura', rate: 0.8 }] });
  assert.equal(id, 'asia-southeast1-b');
  assert.match(label, /^Singapura · asia-southeast1-b · ≈ US\$0\.8\d\d\/jam$/);
  assert.match(releaseText({ current: 'vm-1-1', latest: 'vm-2-1', update: true }), /Versi baru vm-2-1/);
  assert.match(releaseText({ current: 'vm-2-1', latest: 'vm-2-1' }), /versi terbaru/);
  assert.match(releaseText({ current: 'vm-2-1', latest: null }), /belum bisa diperiksa/);
  assert.match(releaseText({ current: null }), /pengembangan/);
});
test('a photo from an older release is uploaded again only when it was reduced', async () => {
  const photo = size => ({ role: 'user', content: [{ type: 'image_url', image_url: { url: 'data:image/png;base64,' + 'A'.repeat(size) } }] });
  const chat = () => [photo(400), photo(2 ** 21), { role: 'assistant', content: 'ok' }];
  assert.equal(await fitMessages(chat(), async () => 'reduced'), 1);
  assert.equal(await fitMessages(chat(), async () => { throw new Error('unreadable'); }), 3);
});
test('a growing answer is cut only where the earlier text can no longer change', () => {
  const cut = text => text.slice(0, settledLength(text));
  assert.equal(cut('Satu\n\nDua\n'), 'Satu\n\n');
  assert.equal(cut('Satu\n\nDua'), '');
  assert.equal(cut('Satu\n\n**Dua**\n'), 'Satu\n\n');
  assert.equal(cut('```py\na = 1\n\nb = 2\n'), '');
  assert.equal(cut('```py\na = 1\n\nb = 2\n```\n\nLanjut\n'), '```py\na = 1\n\nb = 2\n```\n\n');
  assert.equal(cut('````\n```\n\nx\n'), '');
  for (const next of ['2. dua', '- dua', '* dua', '> dua', '   isi']) assert.equal(cut('1. satu\n\n' + next + '\n'), '');
  const text = 'A\n\nB\n\nC\n';
  assert.equal(settledLength(text, settledLength('A\n\nB\n')), 6);
});
test('a tab describes the messages it last read', () => {
  assert.deepEqual(seenOf([]), { count: 0, last: '' });
  const content = [{ type: 'text', text: 'a' }, { type: 'image_url', image_url: { url: 'data:' } }, { type: 'text', text: 'b' }];
  assert.deepEqual(seenOf([{ role: 'user', content: 'x' }, { role: 'user', content }]), { count: 2, last: 'a\nb' });
});
test('the startup log shows the script, or everything before the script runs', () => {
  assert.deepEqual(scriptLines(['kernel: x', 'google_metadata_script_runner[1]: startup-script: apt', 'a startup-script:  b']), ['apt', ' b']);
  assert.deepEqual(scriptLines(['kernel: x']), ['kernel: x']);
});
test('a VM is announced once, and only after its setup was seen', () => {
  const waiting = new Set();
  const see = (...states) => finished(waiting, states.map((status, id) => ({ id, status }))).map(r => r.status);
  assert.deepEqual(see('ready', 'creating', 'downloading', 'creating'), []);
  assert.deepEqual(see('ready', 'starting', 'checking', 'stopping'), []);
  assert.deepEqual(see('failed', 'ready', 'failed', 'ready'), ['ready', 'failed']);
  assert.deepEqual(see('ready', 'ready', 'ready'), []);
});
