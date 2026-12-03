const defaults = { sidebar: null, inspector: null, tree: null, columns: [], listWidths: [null, null, null], iconSize: 39, viewerThumbSize: 164, viewerStripSize: 110 };
export const sizeControls = {
  grid: { id: 'icon-size', field: 'iconSize', css: '--grid-icon', min: 24, max: 128 },
  viewer: { id: 'viewer-strip-size', field: 'viewerStripSize', css: '--viewer-strip-size', min: 64, max: 184 },
  viewerGrid: { id: 'viewer-size', field: 'viewerThumbSize', css: '--viewer-thumb-size', min: 72, max: 320 }
};
const bounds = { sidebar: [120, 420], inspector: [150, 620], tree: [88, 480], column: [120, 1800], name: [76, 2400], modified: [88, 2400], size: [55, 2400], kind: [60, 2400], colorLabel: [60, 2400], permissions: [96, 2400] };
export const listFields = ['name', 'modified', 'size', 'kind', 'colorLabel', 'permissions'];
const shares = [59, 27, 14, 16, 16, 18];
const clamp = (value, min, max) => Math.max(min, Math.min(max, Math.round(value)));

export function layoutControls(app, invoke, demo, notify) {
  let layout = { ...defaults };
  let drag;
  let writes = Promise.resolve();
  const css = app.style;
  const narrow = matchMedia('(max-width:560px)');
  function fields() {
    return layout.listFields ?? (narrow.matches ? ['name', 'size'] : listFields.slice(0, 3));
  }
  narrow.addEventListener('change', () => { paint(); app.dispatchEvent(new Event('list-columns-change')); });
  function toggle(field) {
    const current = fields();
    const next = listFields.filter(key => key === field ? !current.includes(key) : current.includes(key));
    if (!next.length) return;
    layout.listFields = next;
    paint();
    save();
    app.dispatchEvent(new Event('list-columns-change'));
  }
  function paint() {
    for (const key of ['sidebar', 'inspector', 'tree']) {
      if (layout[key]) css.setProperty('--' + key + '-width', layout[key] + 'px');
      else css.removeProperty('--' + key + '-width');
    }
    for (let i = 0; i < 3; i++) {
      const key = '--column-' + i;
      if (layout.columns[i]) css.setProperty(key, '0 0 ' + layout.columns[i] + 'px');
      else css.removeProperty(key);
    }
    const visible = fields();
    const tracks = visible.map(field => {
      const i = listFields.indexOf(field);
      return layout.listWidths[i] ? layout.listWidths[i] + 'px' : 'minmax(' + bounds[field][0] + 'px,' + shares[i] + 'fr)';
    });
    css.setProperty('--list-tracks', tracks.join(' '));
    const minimum = visible.reduce((total, field) => total + (layout.listWidths[listFields.indexOf(field)] || bounds[field][0]), 18 + 8 * (visible.length - 1));
    css.setProperty('--list-minimum', minimum + 'px');
    for (const control of Object.values(sizeControls)) {
      css.setProperty(control.css, layout[control.field] + 'px');
    }
  }
  function load(saved) {
    if (demo) {
      try { saved = JSON.parse(localStorage.getItem('layer-demo-layout')); } catch {}
    }
    layout = { ...defaults, ...saved };
    layout.listWidths = listFields.map((_, i) => layout.listWidths?.[i] ?? null);
    if (layout.listFields) {
      const known = listFields.filter(field => layout.listFields.includes(field));
      layout.listFields = known.length ? known : null;
    }
    paint();
  }
  function save(sizeField = null) {
    const value = { ...layout, columns: [...layout.columns] };
    writes = writes.then(() => {
      if (!demo) return invoke('save_layout', { layout: value, sizeField });
      let stored = {};
      try { stored = JSON.parse(localStorage.getItem('layer-demo-layout')) || {}; } catch {}
      if (sizeField) stored[sizeField] = value[sizeField];
      else {
        for (const { field } of Object.values(sizeControls)) value[field] = stored[field] ?? value[field];
        stored = value;
      }
      localStorage.setItem('layer-demo-layout', JSON.stringify(stored));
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
    if (listFields.includes(key)) {
      const headings = panel.parentElement;
      const widths = listFields.map((field, index) => {
        const width = headings.querySelector('[data-field="' + field + '"]')?.getBoundingClientRect().width;
        return width ? clamp(width, ...bounds[field]) : layout.listWidths[index];
      });
      return { key, width: panel.getBoundingClientRect().width, min: bounds[key][0], max: bounds[key][1], widths };
    }
    if (key === 'tree') {
      const [min, limit] = bounds.tree;
      const max = Math.max(min, Math.min(limit, panel.parentElement.clientWidth / 2));
      return { key, width: panel.getBoundingClientRect().width, min, max };
    }
    const columns = key === 'column' ? [...panel.parentElement.querySelectorAll(':scope > [data-folder]')] : [];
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
    } else if (listFields.includes(key)) {
      layout.listWidths = widths.map((width, i) => listFields[i] === key ? result : width);
    } else layout[key] = result;
    paint();
  }
  app.addEventListener('pointerdown', event => {
    const grip = event.target.closest('[data-resize]');
    if (!grip || event.button !== 0 || event.ctrlKey || drag) return;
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
    else if (listFields.includes(key)) layout.listWidths = layout.listWidths.map((width, i) => listFields[i] === key ? null : width);
    else layout[key] = null;
    paint();
    save();
  }
  app.addEventListener('dblclick', event => {
    const grip = event.target.closest('[data-resize]');
    if (!grip) return;
    const key = grip.dataset.resize;
    if (!listFields.includes(key)) { reset(key); return; }
    const measured = measure(grip);
    const range = document.createRange();
    const heading = grip.parentElement.querySelector('button > span');
    range.selectNodeContents(heading);
    let width = range.getBoundingClientRect().width + 28;
    const selector = key === 'name' ? '.item-name' : '.' + key;
    for (const cell of grip.closest('.list-table').querySelectorAll('.entry.list > ' + selector)) {
      range.selectNodeContents(cell);
      width = Math.max(width, range.getBoundingClientRect().width + 10);
    }
    resize(measured, Math.ceil(width) - measured.width);
    save();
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
  const controlFor = target => Object.values(sizeControls).find(control => control.id === target.id);
  app.addEventListener('input', event => {
    const control = controlFor(event.target);
    if (!control) return;
    const value = clamp(event.target.valueAsNumber, control.min, control.max);
    layout[control.field] = value;
    css.setProperty(control.css, value + 'px');
  });
  app.addEventListener('change', event => {
    const control = controlFor(event.target);
    if (control) save(control.field);
  });
  return { fields, toggle, load, separator, observe, size: field => layout[field] };
}
