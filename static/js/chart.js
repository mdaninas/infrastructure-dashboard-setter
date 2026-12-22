import { el, num, table } from './ui.js';

const svgNode = (tag, attrs, text) => {
  const node = document.createElementNS('http://www.w3.org/2000/svg', tag);
  for (const [key, value] of Object.entries(attrs)) node.setAttribute(key, value);
  if (text != null) node.textContent = text;
  return node;
};

export function rate(value) {
  let unit = 0;
  while (value >= 1000 && unit < 3) {
    value /= 1000;
    unit++;
  }
  return num(value, value < 10 ? 1 : 0) + ' ' + ['B/s', 'KB/s', 'MB/s', 'GB/s'][unit];
}

// Smallest 1, 2 or 5 step above the highest value, so axis labels stay round.
export function ceiling(value) {
  if (!(value > 0)) return 1000;
  const power = 10 ** Math.floor(Math.log10(value));
  return [1, 2, 5, 10].find((n) => n * power >= value) * power;
}

// Newest value, unless it is too old to describe the VM now.
export function newest(points, end, step) {
  const last = points.at(-1);
  return last && end - last[0] <= Math.max(step * 2, 600) ? last[1] : null;
}

// Missing points mean that the VM was off. The line breaks there instead of bridging the gap.
export function segments(points, step) {
  const parts = [];
  for (const point of points) {
    const part = parts.at(-1);
    if (part && point[0] - part.at(-1)[0] <= step * 1.5) part.push(point);
    else parts.push([point]);
  }
  return parts;
}

// Time chart for one or two series in one unit. lines: [{ key, label }].
// max fixes the scale (100 for a percentage). show() takes { start, end, step, series } in seconds.
export function timeChart(title, lines, { format, max, signal }) {
  const plot = el('div', { class: 'plot', tabindex: '0', role: 'group' });
  const tip = el('div', { class: 'plot-tip', hidden: true, 'aria-live': 'polite' });
  const latest = el('p', { class: 'plot-legend' });
  const rows = el('div', { class: 'plot-table' });
  const details = el('details', {}, el('summary', {}, 'Lihat data'), rows);
  const node = el('section', { class: 'panel plot-panel' },
    el('div', { class: 'section-head' }, el('h2', {}, title), latest),
    el('div', { class: 'plot-wrap' }, plot, tip), details);
  let data, times = [], at = -1, place = () => {};
  const clock = (time) => new Date(time * 1000).toLocaleString('id-ID', {
    ...(data.end - data.start > 86400 ? { day: 'numeric', month: 'short' } : {}), hour: '2-digit', minute: '2-digit' });
  const valueAt = (line, time) => line.points.find(([t]) => t === time)?.[1];

  function listRows() {
    if (details.open) rows.replaceChildren(table(['Waktu', ...lines.map((l) => l.label)],
      times.toReversed().map((time) => [clock(time), ...data.lines.map((line) => {
        const value = valueAt(line, time);
        return value == null ? '—' : format(value);
      })])));
  }
  function draw() {
    const width = plot.clientWidth;
    if (!data || !width) return;
    const height = 190, left = 58, right = width - 8, top = 10, bottom = height - 26;
    const scale = max || ceiling(Math.max(0, ...data.lines.flatMap((l) => l.points.map((p) => p[1]))));
    const x = (time) => left + (right - left) * (time - data.start) / (data.end - data.start);
    const y = (value) => bottom - (bottom - top) * Math.min(value, scale) / scale;
    const svg = svgNode('svg', { width, height, 'aria-hidden': 'true' });
    for (const part of [0, 0.5, 1]) {
      svg.append(svgNode('line', { x1: left, x2: right, y1: y(scale * part), y2: y(scale * part), class: 'plot-grid' }),
        svgNode('text', { x: left - 10, y: y(scale * part) + 4, 'text-anchor': 'end' }, format(scale * part)));
    }
    const ticks = width < 480 ? 2 : 4;
    for (let i = 0; i <= ticks; i++) {
      const time = data.start + (data.end - data.start) * i / ticks;
      svg.append(svgNode('text', { x: x(time), y: height - 6,
        'text-anchor': i === 0 ? 'start' : i === ticks ? 'end' : 'middle' }, clock(time)));
    }
    data.lines.forEach((line, i) => {
      for (const part of segments(line.points, data.step)) {
        const path = part.map(([t, v]) => x(t).toFixed(1) + ' ' + y(v).toFixed(1)).join('L');
        if (lines.length === 1 && part.length > 1) svg.append(svgNode('path', { class: 'plot-area',
          d: 'M' + x(part[0][0]) + ' ' + bottom + 'L' + path + 'L' + x(part.at(-1)[0]) + ' ' + bottom + 'Z' }));
        // A zero-length segment still shows a lone point because the caps are round.
        svg.append(svgNode('path', { class: 'plot-line series-' + i, d: 'M' + path + (part.length === 1 ? 'h0.01' : '') }));
      }
    });
    const cursor = svgNode('g', { class: 'plot-cursor' });
    svg.append(cursor);
    plot.replaceChildren(svg);
    place = () => {
      const time = times[at];
      tip.hidden = time == null;
      cursor.replaceChildren();
      if (time == null) return;
      cursor.append(svgNode('line', { x1: x(time), x2: x(time), y1: top, y2: bottom }));
      tip.replaceChildren(el('span', {}, clock(time)), ...data.lines.map((line, i) => {
        const value = valueAt(line, time);
        if (value != null) cursor.append(svgNode('circle', { cx: x(time), cy: y(value), r: 4, class: 'series-' + i }));
        return el('strong', {}, (lines.length > 1 ? line.label + ' ' : '') + (value == null ? '—' : format(value)));
      }));
      tip.style.left = Math.max(0, Math.min(x(time) - tip.offsetWidth / 2, width - tip.offsetWidth)) + 'px';
    };
    plot.onpointermove = plot.onpointerdown = (event) => {
      const time = data.start + (event.clientX - plot.getBoundingClientRect().left - left) / (right - left) * (data.end - data.start);
      at = times.reduce((best, t, i) => Math.abs(t - time) < Math.abs(times[best] - time) ? i : best, 0);
      place();
    };
    place();
  }
  const clear = () => { at = -1; place(); };
  plot.onpointerleave = plot.onblur = clear;
  plot.onkeydown = (event) => {
    const move = { ArrowLeft: -1, ArrowRight: 1 }[event.key];
    if (event.key === 'Escape') clear();
    if (!move || !times.length) return;
    event.preventDefault();
    at = at < 0 ? times.length - 1 : Math.max(0, Math.min(times.length - 1, at + move));
    place();
  };
  details.ontoggle = listRows;
  const resize = new ResizeObserver(draw);
  resize.observe(plot);
  signal.addEventListener('abort', () => resize.disconnect(), { once: true });
  return {
    node,
    show({ start, end, step, series }) {
      const previous = times[at];
      data = { start, end, step, lines: lines.map((line) => ({ ...line, points: series[line.key] })) };
      times = [...new Set(data.lines.flatMap((line) => line.points.map(([t]) => t)))].sort((a, b) => a - b);
      at = times.indexOf(previous);
      plot.setAttribute('aria-label', 'Grafik ' + title + '. Gunakan panah kiri dan kanan untuk membaca nilainya.');
      latest.replaceChildren(...data.lines.map((line, i) => {
        const value = newest(line.points, end, step);
        return el('span', {},
          lines.length > 1 ? el('i', { class: 'series-' + i, 'aria-hidden': 'true' }) : null,
          lines.length > 1 ? line.label + ' ' : null,
          el('strong', {}, value == null ? '—' : format(value)));
      }));
      draw();
      listRows();
    }
  };
}
