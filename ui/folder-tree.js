import { icon } from './icons.js';
import { playMotion } from './motion.js';

export function createFolderTree({ label, attr, separator, navigate }) {
  const pane = document.createElement('aside');
  pane.id = 'folder-tree';
  pane.className = 'folder-tree';
  const list = document.createElement('div');
  list.className = 'tree-list';
  list.setAttribute('role', 'tree');
  pane.append(list);

  const tabs = new WeakMap();
  let view;
  let rows = [];

  function draw({ reveal = false, focus = list.contains(document.activeElement) } = {}) {
    if (!pane.isConnected) return;
    const { path, trail, folders, expanded, config } = view;
    const collator = new Intl.Collator(config.language, { numeric: true, sensitivity: 'base' });
    rows = [];
    const markup = [];
    function add(folder, level, parent) {
      const { path: key, name } = folder;
      const record = folders.get(key);
      const open = expanded.has(key);
      const next = trail.get(key);
      const expandable = !record?.children || record.children.length > 0 || Boolean(next);
      rows.push({ key, parent, level, open, expandable });
      markup.push('<div class="tree-row" role="treeitem" aria-label="' + attr(name) + '" aria-level="' + level +
        '" aria-selected="' + (key === path) + '" data-tree-path="' + attr(key) + '" tabindex="-1"' +
        (key === path ? ' aria-current="location"' : '') + (expandable ? ' aria-expanded="' + open + '"' : '') +
        '><span class="tree-disclosure" aria-hidden="true"' + (expandable ? ' data-disclosure' : '') + '>' +
        (expandable ? icon('chevron') : '') + '</span>' + icon(level === 1 ? config.glyph : 'folder') +
        '<span class="tree-name" dir="auto" title="' + attr(name) + '">' + attr(name) + '</span></div>');
      if (!open) return;

      const children = new Map((record?.children ?? []).map(child => [child.path, child]));
      if (next) children.set(next.path, next);
      const sorted = [...children.values()].filter(child => config.hidden || !child.hidden)
        .map(child => ({ ...child, name: config.title(child.path, child.name) }))
        .sort((a, b) => collator.compare(a.name, b.name));
      for (const child of sorted) add(child, level + 1, key);
      if (record?.error) markup.push('<div class="tree-error" title="' + attr(record.error) + '">' + attr(record.error) + '</div>');
    }
    add(view.root, 1, null);
    const target = rows.findIndex(row => row.key === view.focus);
    const current = rows.findIndex(row => row.key === path);
    const index = target >= 0 ? target : Math.max(0, current);
    view.focus = rows[index].key;
    const scroll = list.scrollTop;
    list.innerHTML = markup.join('');
    const items = list.querySelectorAll('.tree-row');
    items.forEach((node, i) => node.style.setProperty('--tree-indent', Math.min(rows[i].level, 20) * 12 - 7 + 'px'));
    items[index].tabIndex = 0;
    list.scrollTop = scroll;
    if (focus) items[index].focus({ preventScroll: true });
    if (reveal && current >= 0) revealRow(items[current]);
  }

  function revealRow(row) {
    if (!row) return;
    const selected = row.getBoundingClientRect();
    const viewport = list.getBoundingClientRect();
    const visibleTop = Math.max(viewport.top,
      Math.min(viewport.bottom - selected.height, viewport.top + viewport.height * 0.6));
    if (selected.top < viewport.top || selected.top > visibleTop) list.scrollTop += selected.top - visibleTop;
  }

  async function load(state, path, refresh = false) {
    const { folders, config } = state;
    const previous = folders.get(path);
    if (previous?.pending || (!refresh && previous)) return;
    const record = { children: previous?.children, pending: true };
    folders.set(path, record);
    try {
      const children = await config.load(path);
      if (folders.get(path) === record) folders.set(path, { children });
    } catch (error) {
      if (folders.get(path) === record) folders.set(path, { children: record.children, error: config.text(String(error)) });
    }
    if (state === view) draw();
  }

  async function loadTrail(state, path, ancestors) {
    for (const parent of ancestors) {
      if (view !== state || state.path !== path || !pane.isConnected) return;
      if (state.expanded.has(parent)) await load(state, parent);
    }
    if (view === state && state.path === path && pane.isConnected) {
      revealRow(list.querySelector('[aria-current=location]'));
    }
  }

  function focus(index) {
    const row = list.querySelectorAll('.tree-row')[index];
    if (!row) return;
    list.querySelector('.tree-row[tabindex="0"]').tabIndex = -1;
    row.tabIndex = 0;
    view.focus = rows[index].key;
    row.focus();
  }

  function change(row, open) {
    if (!row.expandable || row.open === open) return;
    const state = view;
    state.focus = row.key;
    if (open) {
      state.expanded.add(row.key);
      if (row.key !== state.path) load(state, row.key, true);
    } else state.expanded.delete(row.key);
    draw({ focus: true });
    playMotion(list, 'settle');
  }

  function itemIndex(target) {
    const path = target.closest('.tree-row')?.dataset.treePath;
    return rows.findIndex(row => row.key === path);
  }

  list.addEventListener('click', event => {
    const index = itemIndex(event.target);
    if (index < 0) return;
    const row = rows[index];
    focus(index);
    if (event.target.closest('[data-disclosure]')) change(row, !row.open);
    else if (row.key !== view.path) navigate(row.key);
  });

  list.addEventListener('keydown', event => {
    const index = itemIndex(event.target);
    if (index < 0 || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    const row = rows[index];
    switch (event.key) {
      case 'ArrowDown': focus(index + 1); break;
      case 'ArrowUp': focus(index - 1); break;
      case 'Home': focus(0); break;
      case 'End': focus(rows.length - 1); break;
      case 'ArrowRight':
        if (!row.open) change(row, true);
        else if (rows[index + 1]?.parent === row.key) focus(index + 1);
        break;
      case 'ArrowLeft':
        if (row.expandable && row.open) change(row, false);
        else focus(rows.findIndex(item => item.key === row.parent));
        break;
      case ' ':
      case 'Enter':
        if (row.key !== view.path) navigate(row.key);
        break;
      default: return;
    }
    event.preventDefault();
    event.stopPropagation();
  });

  function update(browser, tab, config, preserveFocus = false) {
    const [rootPath, name] = config.crumbs[0];
    const path = config.crumbs.at(-1)[0];
    const previous = tabs.get(tab);
    if (!previous || previous.source !== config.source || previous.root.path !== rootPath) {
      tabs.set(tab, { source: config.source, root: { path: rootPath, name }, folders: new Map(), expanded: new Set() });
    }
    const state = tabs.get(tab);
    const switched = view !== state;
    const moved = state.path !== path;
    view = state;
    state.config = config;
    state.root.name = name;
    state.path = path;
    state.trail = new Map(config.crumbs.slice(0, -1).map(([parent], index) => {
      const [child, name] = config.crumbs[index + 1];
      return [parent, { path: child, name }];
    }));
    state.folders.set(path, { children: config.children });
    if (moved) {
      for (const [ancestor] of config.crumbs) state.expanded.add(ancestor);
      state.focus = path;
    }
    const focus = preserveFocus || list.contains(document.activeElement);
    const attached = pane.parentNode === browser;
    if (!attached) {
      pane.querySelector('.resize-grip')?.remove();
      pane.insertAdjacentHTML('afterbegin', separator('tree', label('folderTreeWidth')));
      browser.prepend(pane);
    }
    if (switched) list.scrollTop = 0;
    list.setAttribute('aria-label', label('folderTree'));
    draw({ reveal: moved || switched || !attached, focus });
    if (moved || switched || !attached) loadTrail(state, path, [...state.trail.keys()].reverse());
  }

  function invalidate(paths) {
    if (!view || view.source !== 'local') return;
    for (const path of paths) {
      if (path === view.path || !view.folders.has(path)) continue;
      view.folders.delete(path);
      if (pane.isConnected && view.expanded.has(path)) load(view, path);
    }
  }

  return { update, invalidate, close: () => pane.remove() };
}
