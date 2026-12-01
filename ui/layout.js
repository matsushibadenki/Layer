const defaults = { sidebar: null, inspector: null, columns: [], iconSize: 39 };
const bounds = { sidebar: [120, 420], inspector: [150, 620], column: [120, 1800] };
const clamp = (value, min, max) => Math.max(min, Math.min(max, Math.round(value)));

export function layoutControls(app, invoke, demo, notify) {
  let layout = { ...defaults };
  let drag;
  let writes = Promise.resolve();
  const css = app.style;
  function paint() {
    for (const key of ['sidebar', 'inspector']) {
      if (layout[key]) css.setProperty('--' + key + '-width', layout[key] + 'px');
      else css.removeProperty('--' + key + '-width');
    }
    for (let i = 0; i < 3; i++) {
      const key = '--column-' + i;
      if (layout.columns[i]) css.setProperty(key, '0 0 ' + layout.columns[i] + 'px');
      else css.removeProperty(key);
    }
    css.setProperty('--grid-icon', layout.iconSize + 'px');
  }
  function load(saved) {
    if (demo) {
      try { saved = JSON.parse(localStorage.getItem('layer-demo-layout')); } catch {}
    }
    layout = { ...defaults, ...saved };
    paint();
  }
  function save() {
    const value = { ...layout, columns: [...layout.columns] };
    writes = writes.then(() => {
      if (demo) localStorage.setItem('layer-demo-layout', JSON.stringify(value));
      else return invoke('save_layout', { layout: value });
    }).catch(notify);
  }
  function separator(key, title) {
    const [low, high] = bounds[key];
    return '<div class="resize-grip" data-resize="' + key + '" role="separator" tabindex="0" aria-orientation="vertical" aria-label="' + title +
      '" title="' + title + '" aria-valuemin="' + low + '" aria-valuemax="' + high + '"></div>';
  }
  const observer = new ResizeObserver(entries => {
    for (const { target } of entries) {
      target.querySelector(':scope > .resize-grip')?.setAttribute('aria-valuenow', Math.round(target.getBoundingClientRect().width));
    }
  });
  function observe() {
    observer.disconnect();
    for (const grip of app.querySelectorAll('.resize-grip')) observer.observe(grip.parentElement);
  }
  function measure(grip) {
    const key = grip.dataset.resize;
    const panel = grip.parentElement;
    const columns = key === 'column' ? [...panel.parentElement.children] : [];
    const other = key === 'sidebar' ? '.inspector' : '.sidebar';
    const opposite = app.querySelector('.workspace > ' + other);
    const available = key === 'column' ? 1800 : app.querySelector('.workspace').clientWidth -
      (opposite && getComputedStyle(opposite).position !== 'absolute' ? opposite.offsetWidth : 0) - 148;
    const [min, limit] = bounds[key];
    return { key, min, max: Math.max(min, Math.min(limit, available)), width: panel.getBoundingClientRect().width,
      index: columns.indexOf(panel), widths: columns.map(el => clamp(el.getBoundingClientRect().width, 120, 1800)) };
  }
  function resize(measured, dx) {
    const { key, width, max, min, index, widths } = measured;
    const result = clamp(width + (key === 'inspector' ? -dx : dx), min, max);
    if (key === 'column') {
      const next = widths.slice();
      next[index] = result;
      if (index + 1 < next.length) next[index + 1] = clamp(widths[index + 1] + widths[index] - result, min, max);
      layout.columns = next.concat(layout.columns.slice(next.length));
    } else layout[key] = result;
    paint();
  }
  app.addEventListener('pointerdown', event => {
    const grip = event.target.closest('[data-resize]');
    if (!grip || event.button !== 0 || drag) return;
    event.preventDefault();
    grip.focus({ preventScroll: true });
    grip.setPointerCapture(event.pointerId);
    drag = { grip, id: event.pointerId, start: event.clientX, measured: measure(grip), before: { ...layout }, moved: false };
    app.classList.add('drag-sizing');
  });
  app.addEventListener('pointermove', event => {
    if (!drag || drag.id !== event.pointerId || (!drag.moved && event.clientX === drag.start)) return;
    drag.moved = true;
    resize(drag.measured, event.clientX - drag.start);
  });
  function finish(event) {
    if (!drag || event.pointerId !== drag.id) return;
    if (event.type === 'pointerup' && drag.moved) save();
    else { layout = drag.before; paint(); }
    app.classList.remove('drag-sizing');
    drag = null;
  }
  for (const type of ['pointerup', 'pointercancel', 'lostpointercapture']) app.addEventListener(type, finish);
  function reset(key) {
    if (key === 'column') layout.columns = [];
    else layout[key] = null;
    paint();
    save();
  }
  app.addEventListener('dblclick', event => {
    if (event.target.dataset.resize) reset(event.target.dataset.resize);
  });
  app.addEventListener('keydown', event => {
    const key = event.target.dataset.resize;
    if (!key || !['ArrowLeft', 'ArrowRight', 'Home'].includes(event.key)) return;
    event.preventDefault();
    event.stopPropagation();
    if (event.key === 'Home') reset(key);
    else {
      resize(measure(event.target), (event.key === 'ArrowLeft' ? -1 : 1) * (event.shiftKey ? 32 : 8));
      save();
    }
  });
  app.addEventListener('input', event => {
    if (event.target.id !== 'icon-size') return;
    layout.iconSize = clamp(event.target.valueAsNumber, 24, 128);
    paint();
  });
  app.addEventListener('change', event => { if (event.target.id === 'icon-size') save(); });
  return { load, separator, observe, iconSize: () => layout.iconSize };
}
