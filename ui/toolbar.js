import { icon } from './icons.js';
import { windowBar } from './window-bar.js';

const defaults = ['launcher', 'favorites', 'back', 'forward', 'grid', 'list', 'columns', 'viewer', 'viewerGrid', 'folderTree', 'flex', 'newWindow', 'toggleTabs', 'inspector', 'server', 'ai', 'settings', 'search'];
const glyphs = { launcher: 'rail', favorites: 'sidebar', flex: 'expand', space: 'space', server: 'network' };
export function toolbarEditor({ invoke, demo, label, render, notify }) {
  const sheet = document.querySelector('#toolbar-editor');
  const defaultItems = demo ? defaults.filter(key => key !== 'toggleTabs') : defaults;
  const choices = [...defaultItems, 'space'];
  let items = [...defaultItems], draft = [], selected = -1, drag;
  const spacer = key => ['space','flex'].includes(key);
  function load(saved) {
    if (demo) try {
      const stored = JSON.parse(localStorage.getItem('layer-demo-toolbar'));
      saved = stored?.items ?? stored;
      if (Array.isArray(stored) && stored.includes('columns') && !stored.includes('viewer')) {
        stored.splice(stored.indexOf('columns') + 1, 0, 'viewer');
      }
      if (!stored?.version && Array.isArray(saved) && saved.includes('viewer') && !saved.includes('viewerGrid')) {
        saved.splice(saved.indexOf('viewer') + 1, 0, 'viewerGrid');
      }
      if ((stored?.version ?? 0) < 3 && Array.isArray(saved) && saved.length < 40 &&
          saved.includes('viewerGrid') && !saved.includes('folderTree')) {
        saved.splice(saved.indexOf('viewerGrid') + 1, 0, 'folderTree');
      }
    } catch {}
    items = Array.isArray(saved) ? saved.filter(key => choices.includes(key)) : [...defaultItems];
  }
  function draw() {
    const chip = (key, index, palette) => '<button type="button" draggable="true" class="toolbar-chip" ' +
      (palette ? 'data-add="' + key + '"' : 'data-slot="' + index + '" aria-pressed="' + (selected === index) + '"') + '>' +
      icon(glyphs[key] || key) + '<span>' + label(key) + '</span></button>';
    const control = (command, text, disabled = false) => '<button type="button" class="ai-control" data-edit="' + command + '"' +
      (disabled ? ' disabled' : '') + '>' + label(text) + '</button>';
    sheet.innerHTML = windowBar({ title: label('customToolbar'), titleId: 'toolbar-title', closeLabel: label('closeDialog') }) +
      '<div class="window-dialog-body"><h3>' + label('arrangement') + '</h3>' +
      '<div class="toolbar-slots" data-zone="slots">' + draft.map((key, i) => chip(key, i, false)).join('') + '</div><div class="editor-actions">' +
      control('left','earlier',selected <= 0) + control('right','later',selected < 0 || selected >= draft.length - 1) +
      control('remove','removeItem',selected < 0) + '</div><h3>' + label('availableTools') + '</h3><div class="toolbar-palette" data-zone="palette">' +
      choices.filter(key => spacer(key) || !draft.includes(key)).map(key => chip(key, -1, true)).join('') +
      '</div><div class="editor-actions editor-footer">' + control('reset','reset') + control('cancel','cancel') + control('save','confirm') + '</div></div>';
  }
  function insert(key, index) {
    if (!choices.includes(key) || draft.length >= 40 || (!spacer(key) && draft.includes(key))) return;
    draft.splice(index, 0, key);
    selected = index;
  }
  function move(from, to) {
    const [item] = draft.splice(from, 1);
    draft.splice(to, 0, item);
    selected = to;
  }
  function remove(i) {
    draft.splice(i, 1);
    selected = Math.min(i, draft.length - 1);
  }
  sheet.addEventListener('click', async event => {
    const button = event.target.closest('button');
    if (!button || button.hasAttribute('data-window-close')) return;
    const { add, slot, edit } = button.dataset;
    if (add) insert(add, draft.length);
    if (slot != null) selected = Number(slot);
    if (edit === 'left') move(selected, selected - 1);
    if (edit === 'right') move(selected, selected + 1);
    if (edit === 'remove') remove(selected);
    if (edit === 'cancel') { sheet.close(); return; }
    if (edit === 'reset') { draft = [...defaultItems]; selected = -1; }
    if (edit === 'save') {
      try {
        if (demo) localStorage.setItem('layer-demo-toolbar', JSON.stringify({ version: 3, items: draft }));
        else await invoke('save_toolbar', { items: draft });
        items = [...draft];
        sheet.close();
        render();
      } catch (error) { notify(error); }
      return;
    }
    draw();
    sheet.querySelector('[data-slot="' + selected + '"]')?.focus();
  });
  sheet.addEventListener('dragstart', event => {
    const chip = event.target.closest('[draggable=true]');
    if (!chip) return;
    drag = chip.dataset.add ? { key: chip.dataset.add } : { from: Number(chip.dataset.slot) };
    event.dataTransfer.setData('text/plain', 'layer-toolbar');
    event.dataTransfer.effectAllowed = 'copyMove';
  });
  sheet.addEventListener('dragover', event => {
    if (drag && event.target.closest('[data-zone]')) event.preventDefault();
  });
  sheet.addEventListener('drop', event => {
    const zone = event.target.closest('[data-zone]')?.dataset.zone;
    if (!drag || !zone) return;
    event.preventDefault();
    if (zone === 'slots') {
      const target = event.target.closest('[data-slot]');
      let index = target ? Number(target.dataset.slot) : draft.length;
      if (target && event.clientX > target.getBoundingClientRect().left + target.offsetWidth / 2) index++;
      if (drag.key) insert(drag.key, index);
      else move(drag.from, drag.from < index ? index - 1 : index);
    } else if (drag.from != null) remove(drag.from);
    drag = null;
    draw();
  });
  sheet.addEventListener('dragend', () => { drag = null; });
  return { load, keys: () => items, open() { draft = [...items]; selected = -1; draw(); sheet.showModal(); } };
}
