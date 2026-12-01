import { applyTypography, sizes, families, fontStatus, fontWeights, effectiveWeight } from './typography.js';
import { toolbarEditor } from './toolbar.js';
import { installFileDrag } from './file-drag.js';
import { layoutControls } from './layout.js';
import { createLauncher } from './launcher.js';
import { labels } from './labels.js';
import { icon, folderIcon, colorLabels } from './icons.js';
import { aiPanel } from './ai.js';
import { remoteBrowser } from './remote.js';

const params = new URLSearchParams(location.search);
const isPreferences = params.get('panel') === 'preferences';
const sectionIds = ['theme', 'language', 'ai', 'server', 'launcher'];
let preferenceSection = sectionIds.includes(params.get('section')) ? params.get('section') : 'theme';
const floating = params.get('panel') === 'inspector';
const demo = params.has('demo') && !window.__TAURI__;
const tauri = window.__TAURI__;
const invoke = tauri?.core.invoke ?? (demo ? (await import('./demo.js')).demoInvoke : async () => { throw 'unsupported'; });
const app = document.querySelector('#app');
const dialog = document.querySelector('#dialog');
const input = document.querySelector('#dialog-input');
const message = document.querySelector('#status');
const html = document.documentElement;
let preferences = { theme: 'system', language: 'system', font: 'system', fontSize: '13', fontWeight: '400' };
let sidebarOpen = false;
let desktopSidebar = true;
let pathDraft = null;
let menuOpen = false;
let sort = { field: 'name', asc: true };
let query = '';
let documentState;
let lastPointer;
let selectionAnchor;
let selectedPaths = new Set();
let pasting = false;
let noticeTimer;
let actionQueue = Promise.resolve();

function loadPreferences() {
  try { preferences = { ...preferences, ...JSON.parse(localStorage.getItem('strata-preferences')) }; }
  catch { /* Defaults remain available when storage is restricted. */ }
}
function locale() {
  if (labels[preferences.language]) return preferences.language;
  if (navigator.language.startsWith('ja')) return 'ja';
  if (navigator.language.startsWith('zh')) return 'zh-CN';
  return 'en';
}
function t(key) { return labels[locale()][key] ?? key; }
function applyPreferences() {
  html.lang = locale();
  html.dataset.theme = preferences.theme;
  applyTypography(preferences, locale());
}
function savePreference(field, value) {
  preferences[field] = value;
  try { localStorage.setItem('strata-preferences', JSON.stringify(preferences)); }
  catch { /* The active window can still apply the preference. */ }
  applyPreferences();
  render();
}
loadPreferences();
applyPreferences();

const escape = (value) => String(value ?? '').replace(/[&<>"']/g, (letter) => ({
  '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;'
})[letter]);
const attr = value => escape(value).replace(/\r/g, '&#13;');
const label = (key) => escape(t(key));
const action = (name, value) => 'data-action="' + attr(name) + '"' + (value === undefined ? '' : ' data-value="' + attr(value) + '"');
function button(text, glyph = text, { name = text, value, pressed, disabled = false } = {}) {
  return '<button class="tool" type="button" ' + action(name, value) +
    ' title="' + label(text) + '" aria-label="' + label(text) + '"' +
    (pressed === undefined ? '' : ' aria-pressed="' + pressed + '"') +
    (disabled ? ' disabled' : '') + '>' + icon(glyph) + '</button>';
}
function date(value) {
  if (value == null) return '—';
  return new Intl.DateTimeFormat(locale(), { dateStyle: 'medium', timeStyle: 'short' }).format(new Date(value * 1000));
}
function size(value) {
  if (value == null) return '—';
  const unit = value >= 1e9 ? 'gigabyte' : value >= 1e6 ? 'megabyte' : value >= 1e3 ? 'kilobyte' : 'byte';
  const divisor = { gigabyte: 1e9, megabyte: 1e6, kilobyte: 1e3, byte: 1 }[unit];
  return new Intl.NumberFormat(locale(), { style: 'unit', unit, unitDisplay: 'short', maximumFractionDigits: 1 }).format(value / divisor);
}
function visible(entries, search = '') {
  const needle = search.trim().toLocaleLowerCase(locale());
  const collator = new Intl.Collator(locale(), { numeric: true, sensitivity: 'base' });
  return entries.filter(item => (documentState.hidden || !item.hidden) && item.name.toLocaleLowerCase(locale()).includes(needle))
    .sort((a, b) => {
      const folders = Number(b.kind === 'folder') - Number(a.kind === 'folder');
      if (folders) return folders;
      const comparison = sort.field === 'name' ? collator.compare(a.name, b.name) :
        (a[sort.field] ?? -1) - (b[sort.field] ?? -1);
      return (sort.asc ? 1 : -1) * (comparison || collator.compare(a.name, b.name));
    });
}
function placeTitle(path, fallback) {
  const place = documentState.places.find(item => item.path === path);
  return place ? labels[locale()][place.label] ?? fallback : fallback;
}
function folderTitle(path) {
  return placeTitle(path, documentState.crumbs.find(([crumb]) => crumb === path)?.[1] ?? documentState.columns.find(column => column.path === path)?.name ?? path);
}
function placeButton(place) {
  return '<button class="place" ' + action('navigate', place.path) + (place.path === documentState.path ? ' aria-current="location"' : '') +
    ' title="' + attr(place.path) + '">' + icon(({ documents: 'file', workspace: 'folder' })[place.label] || place.label) + '<span>' + escape(placeTitle(place.path, folderTitle(place.path))) + '</span></button>';
}
function side() {
  const places = documentState.places;
  return '<aside class="sidebar" data-desktop="' + desktopSidebar + '" data-open="' + sidebarOpen + '">' +
    '<nav aria-label="' + label('favorites') + '"><div class="group-title">' + label('favorites') + '</div>' +
    places.filter(p => !['root', 'workspace'].includes(p.label)).map(placeButton).join('') +
    '<div class="group-title">' + label('locations') + '</div>' +
    places.filter(p => ['root', 'workspace'].includes(p.label)).map(placeButton).join('') + '</nav>' + layout.separator('sidebar', label('sidebarWidth')) + '</aside>';
}
function crumbs() {
  if (pathDraft !== null) return '<nav class="crumbs" aria-label="' + label('location') + '"><form class="address-line"><input id="path-input" aria-label="' + label('editPath') + '" value="' + attr(pathDraft) + '" autocomplete="off" autocapitalize="off" spellcheck="false"></form></nav>';
  return '<nav class="crumbs" aria-label="' + label('location') + '">' + documentState.crumbs.map(([path, name], index, paths) =>
    index === paths.length - 1 ? '<button class="crumb-current" ' + action('editPath') + ' aria-current="location" title="' + label('editPath') + '">' + escape(placeTitle(path, name)) + '</button>' :
      '<button ' + action('navigate', path) + ' title="' + attr(path) + '">' + escape(placeTitle(path, name)) + '</button>' + icon('chevron')
  ).join('') + '</nav>';
}
function editPath() {
  pathDraft = documentState.path;
  app.querySelector('.crumbs').outerHTML = crumbs();
  const field = app.querySelector('#path-input');
  field.focus();
  field.select();
}
function typographySettings() {
  const names = { system: t('system'), serif: t('serifFont'), monospace: t('monoFont'), notoSans: 'Noto Sans', notoSerif: 'Noto Serif' };
  const select = (field, choices) => '<label>' + label(field) + '<select data-preference="' + field + '">' +
    choices.map(([value, name]) => '<option value="' + attr(value) + '"' +
      (String(field === 'fontWeight' ? effectiveWeight(preferences) : preferences[field]) === String(value) ? ' selected' : '') + '>' + escape(name) + '</option>').join('') + '</select></label>';
  return '<div class="type-settings">' + select('fontSize', sizes.map(size => [size, size + ' px'])) +
    select('font', families.map(key => [key, names[key]])) +
    select('fontWeight', fontWeights(preferences.font).map(weight => [weight, weight === 400 ? weight + ' · ' + t('regular') : weight === 700 ? weight + ' · ' + t('bold') : String(weight)])) + '<div class="font-feedback" role="status"></div></div>';
}
function fontFeedback() {
  const feedback = app.querySelector('.font-feedback');
  if (!feedback) return;
  const state = fontStatus();
  feedback.textContent = state ? t(state) : '';
  if (state === 'fontFailed') feedback.insertAdjacentHTML('beforeend', '<button class="ai-control" ' + action('retryFont') + '>' + label('retry') + '</button>');
}
document.addEventListener('font-status', fontFeedback);
window.addEventListener('languagechange', () => { if (preferences.language === 'system') { applyPreferences(); render(); } });
function preferencesView() {
  const sections = [['theme', 'appearance'], ['language', 'language'], ['ai', 'ai'], ['server', 'network'], ['launcher', 'rail']];
  const values = preferenceSection === 'theme'
    ? ['system', 'light', 'dark'].map(key => [key, t(key)])
    : [['system', t('system')], ['ja', '日本語'], ['en', 'English'], ['zh-CN', '简体中文']];
  document.title = t('settings') + ' · Layer';
  return '<div class="preferences-layout"><nav class="preferences-side" aria-label="' + label('settings') + '">' +
    sections.map(([key, glyph]) => '<button class="place" ' + action('preferenceSection', key) +
      (preferenceSection === key ? ' aria-current="page"' : '') + '>' + icon(glyph) + '<span>' + label(key) + '</span></button>').join('') +
    '</nav><main class="preferences-pane"><h1 id="preference-heading">' + label(preferenceSection) + '</h1>' +
    (preferenceSection === 'launcher' ? '<form class="home-setting"><label>' + label('homeFolder') +
      '<input name="homeFolder" required value="' + attr(launcher.home() || '') + '" spellcheck="false"></label><div>' +
      '<button class="ai-control" type="submit">' + label('save') + '</button> ' +
      (demo ? '' : '<button class="ai-control" type="button" ' + action('chooseHome') + '>' + label('chooseFolder') + '</button> ') +
      '<button class="ai-control" type="button" ' + action('resetHome') + '>' + label('reset') + '</button></div></form>' :
    ['server', 'ai'].includes(preferenceSection) ? '<div class="connection-editor"></div>' :
    '<fieldset aria-labelledby="preference-heading">' + values.map(([value, name]) =>
      '<label><input type="radio" name="' + preferenceSection + '" data-preference="' + preferenceSection + '" value="' + attr(value) + '"' +
      (preferences[preferenceSection] === value ? ' checked' : '') + '><span>' + escape(name) + '</span></label>').join('') +
    '</fieldset>' + (preferenceSection === 'theme' ? typographySettings() : '')) + '</main></div>';
}
async function openPreferences(section = null) {
  if (tauri) {
    try { await invoke('open_preferences', { language: locale(), section }); } catch (error) { notify(error); }
  } else if (demo) {
    window.open('?demo&panel=preferences&section=' + (section || 'theme'), 'layerPreferences', 'popup,width=620,height=420')?.focus();
  }
}
function fileMenu() {
  return '<div class="settings-wrap">' + button('actions', 'more', { pressed: menuOpen }) + (menuOpen ?
    '<section class="settings" aria-label="' + label('actions') + '">' +
    '<button class="settings-action" ' + action('hidden') + ' aria-pressed="' + documentState.hidden + '">' + label('hidden') +
    (documentState.hidden ? ' <span aria-hidden="true">✓</span>' : '') + '</button>' +
    '<button class="settings-action" ' + action('chooseLabel') + (selectedPaths.size ? '' : ' disabled') + '>' + label('colorLabel') + '</button>' +
    (!demo ? '<div class="edit-actions">' + ['copy', 'cut', 'paste'].map(key =>
      '<button class="settings-action" ' + action(key) + ((key === 'paste' ? !documentState.clipboard_count : !selectedPaths.size) ? ' disabled' : '') + '>' + label(key) + '</button>'
    ).join('') + '</div>' : '') +
    '<button class="settings-action" ' + action('go') + '>' + label('go') + '</button>' +
    ['newWindow', 'customToolbar'].map(key => '<button class="settings-action" ' + action(key) + '>' + label(key) + '</button>').join('') + '</section>' : '') + '</div>';
}
function panelRoot(id) {
  const modal = document.getElementById(id);
  if (!isPreferences) return modal;
  const section = document.createElement('section');
  section.id = id;
  modal.remove();
  return section;
}
const aiRoot = panelRoot('ai-dialog');
const serverRoot = panelRoot('remote-dialog');
const showRemote = remoteBrowser(demo ? async command => {
  if (command === 'remote_status') return null;
  throw 'unsupported';
} : invoke, locale, t, serverRoot, isPreferences, () => openPreferences('server'));
const showAi = aiPanel(demo ? async command => {
  if (command === 'ai_status') return {};
  throw 'aiNetwork';
} : invoke, locale, aiRoot, isPreferences, () => openPreferences('ai'), () => t('settings'));
const layout = layoutControls(app, invoke, demo, notify);
const launcher = createLauncher({ invoke, demo, label, attr, render, navigate: path => send('navigate', path) });
const barEditor = toolbarEditor({ invoke, demo, label, render, notify });
function toolbar() {
  const controls = {
    launcher: button('launcher', 'rail', { name: 'toggleRail', pressed: launcher.visible() }),
    favorites: button('favorites', 'sidebar', { name: 'sidebar', pressed: matchMedia('(min-width:761px)').matches ? desktopSidebar : sidebarOpen }),
    back: button('back', 'back', { disabled: !documentState.back }),
    forward: button('forward', 'forward', { disabled: !documentState.forward }),
    inspector: button('inspector', 'inspector', { pressed: documentState.inspector !== 'closed' }),
    server: button('server', 'network', { name: 'remote' }), ai: button('ai'), settings: button('settings'), newWindow: button('newWindow'),
    flex: '<span class="toolbar-flex"></span>', space: '<span class="toolbar-space"></span>',
    search: '<label class="search">' + icon('search') + '<input id="search" type="search" spellcheck="false" autocomplete="off" aria-label="' +
      label('search') + '" placeholder="' + label('search') + '" value="' + attr(query) + '"></label>'
  };
  for (const mode of ['grid','list','columns']) controls[mode] = button(mode, mode, { name: 'mode', value: mode, pressed: documentState.mode === mode });
  return '<header class="toolbar">' + barEditor.keys().map(key => controls[key]).join('') + '</header>';
}
function openFileWindow() {
  if (demo) window.open('?demo&folder=' + encodeURIComponent(documentState.path), '_blank');
  else invoke('new_file_window').catch(notify);
}
app.addEventListener('contextmenu', event => {
  const row = event.target.closest('.entry[data-action=select]');
  if (row) {
    event.preventDefault();
    const path = row.dataset.value;
    const paths = selectedPaths.has(path) ? [...selectedPaths] : [path];
    if (!selectedPaths.has(path)) send('select', path);
    chooseLabel(paths);
    return;
  }
  if (event.target.closest('.toolbar')) { event.preventDefault(); barEditor.open(); }
});
function entryIcon(item, tile = false) {
  return item.kind === 'folder' ? folderIcon(item, tile) : icon(item.kind);
}
function chooseLabel(paths) {
  if (!paths.length) return;
  const dialog = document.querySelector('#label-dialog');
  const selected = new Set(paths);
  const colors = new Set(documentState.entries.filter(entry => selected.has(entry.path)).map(entry => entry.color_label || 'none'));
  const common = colors.size === 1 ? [...colors][0] : null;
  dialog.innerHTML = '<header><h2 id="label-title">' + label('colorLabel') + '</h2><button type="button" data-dismiss aria-label="' + label('closeDialog') + '">' + icon('close') + '</button></header><div class="label-options">' +
    ['none', ...colorLabels].map(color => '<button type="button" data-color="' + color + '" aria-pressed="' + (color === common) +
      '" aria-label="' + label('label_' + color) + '" title="' + label('label_' + color) + '"><i aria-hidden="true"></i></button>').join('') + '</div>';
  dialog.onclick = event => {
    const choice = event.target.closest('button');
    if (!choice) return;
    dialog.close();
    if (choice.dataset.color) send('setLabel', JSON.stringify({paths, color: choice.dataset.color}));
  };
  dialog.showModal();
  (dialog.querySelector('[aria-pressed=true]') || dialog.querySelector('[data-color=none]')).focus();
}
function row(item, layout = 'list', behavior = 'select', current = false) {
  const active = current || selectedPaths.has(item.path);
  const details = layout === 'list' ? '<span class="modified">' + escape(date(item.modified)) + '</span><span class="size">' + escape(size(item.bytes)) + '</span>' : '';
  return '<button class="entry ' + layout + '" ' + action(behavior, item.path) + (behavior === 'select' && !demo ? ' draggable="true" data-entry-kind="' + attr(item.kind) + '"' : '') + ' aria-pressed="' + active + '" title="' +
    attr(item.name + (item.color_label ? ' · ' + t('label_' + item.color_label) : '')) + '"><span class="item-name">' + entryIcon(item, layout === 'tile') + '<span>' +
    (colorLabels.includes(item.color_label) ? '<i class="label-dot" data-color="' + item.color_label + '" aria-label="' + label('label_' + item.color_label) + '"></i>' : '') + escape(item.name) + '</span></span>' + details + '</button>';
}
function listing(items) {
  if (documentState.mode === 'columns') {
    const parent = documentState.columns.find(column => column.path !== documentState.selected?.path);
    const child = documentState.columns.find(column => column.path === documentState.selected?.path);
    const column = (path, content) => '<section class="column" data-folder="' + attr(path) + '"><div class="column-body"><h2 title="' + attr(path) + '">' + escape(folderTitle(path)) + '</h2>' +
      (content || '<p class="empty">' + label('empty') + '</p>') + '</div>' + layout.separator('column', label('columnWidth') + ' · ' + attr(folderTitle(path))) + '</section>';
    return '<div class="entries columns">' + (parent ? column(parent.path, visible(parent.entries).filter(item => item.kind === 'folder')
      .map(item => row(item, 'compact', 'navigate', item.path === documentState.path)).join('')) : '') +
      column(documentState.path, items.map(item => row(item, 'compact')).join('')) +
      (child ? column(child.path, visible(child.entries).map(item => row(item, 'compact', item.kind === 'folder' ? 'navigate' : 'child')).join('')) : '') + '</div>';
  }
  if (documentState.mode === 'grid') {
    return '<div class="entries grid-items">' + (items.map(item => row(item, 'tile')).join('') || '<p class="empty">' + label('empty') + '</p>') + '</div>';
  }
  const head = [['name', 'name'], ['modified', 'modified'], ['size', 'bytes']].map(([name, field]) =>
    '<button class="' + name + '" ' + action('sort', field) + '>' + label(name) +
    (sort.field === field ? '<span class="sort-arrow" aria-hidden="true">' + (sort.asc ? '▴' : '▾') + '</span>' : '') + '</button>'
  ).join('');
  return '<div class="entries"><div class="list-head">' + head + '</div>' +
    (items.map(item => row(item)).join('') || '<p class="empty">' + label('empty') + '</p>') + '</div>';
}
function inspector() {
  const item = documentState.selected;
  const controls = floating ? button('dock') : (demo ? '' : button('float')) + button('close', 'close', { name: 'inspector' });
  const fields = item ? [['kind', t(item.kind)], ['location', folderTitle(documentState.path)],
    ['modified', date(item.modified)], ['size', size(item.bytes)]] : [];
  if (item?.color_label) fields.push(['colorLabel', t('label_' + item.color_label)]);
  return '<aside class="inspector">' + (floating ? '' : layout.separator('inspector', label('inspectorWidth'))) + '<div class="inspector-body"><div class="panel-bar"><h2>' + label('inspector') + '</h2>' + controls + '</div>' +
    (item ? '<div class="item-preview"><div class="large-icon">' + entryIcon(item) + '</div><h3>' + escape(item.name) + '</h3></div>' +
      '<dl>' + fields.map(([key, value]) => '<dt>' + label(key) + '</dt><dd>' + escape(value) + '</dd>').join('') + '</dl>' +
      (documentState.preview == null ? '' : '<section class="text-preview"><h2>' + label('preview') + '</h2><pre>' + escape(documentState.preview) + '</pre></section>') :
      '<div class="panel-empty">' + icon('inspector') + '<p>' + (selectedPaths.size > 1 ? selectionCount() : label('noSelection')) + '</p></div>') + '</div></aside>';
}
function syncSelection(items) {
  for (const entry of app.querySelectorAll('[data-action="select"]')) {
    entry.setAttribute('aria-pressed', String(selectedPaths.has(entry.dataset.value)));
  }
  const panel = app.querySelector('.inspector');
  if (panel) panel.outerHTML = inspector();
  const footer = app.querySelector('.status');
  if (footer) footer.innerHTML = status(items);
  const tools = app.querySelector('.file-actions');
  if (tools) tools.innerHTML = fileActions();
}
function selectionCount() {
  return label('selected').replace('{n}', new Intl.NumberFormat(locale()).format(selectedPaths.size));
}
function status(items) {
  const slider = documentState.mode === 'grid' ? '<input id="icon-size" type="range" min="24" max="128" step="1" value="' +
    layout.iconSize() + '" title="' + label('iconSize') + '" aria-label="' + label('iconSize') + '">' : '';
  return '<span>' + (selectedPaths.size ? selectionCount() : '') + '</span><span class="status-end"><span>' +
    label('count').replace('{n}', new Intl.NumberFormat(locale()).format(items.length)) + '</span>' + slider + '</span>';
}
function fileActions() {
  const selected = !!documentState.selected;
  return button('open', 'open', { disabled: !selected }) + button('refresh') +
    (demo ? '' : button('newFolder', 'newFolder', { name: 'mkdir' }) + button('rename', 'rename', { disabled: !selected }) +
      (documentState.trash ? button('trash', 'trash', { disabled: !selected }) : '')) + fileMenu();
}
function render(selectionOnly = false) {
  if (isPreferences) {
    for (const field of app.querySelectorAll('input[type=password]')) field.value = '';
    app.innerHTML = preferencesView();
    fontFeedback();
    const host = app.querySelector('.connection-editor');
    if (host) {
      const ai = preferenceSection === 'ai';
      host.append(ai ? aiRoot : serverRoot);
      (ai ? showAi : showRemote)().catch(notify);
    }
    return;
  }
  if (!documentState) {
    app.innerHTML = '<p class="empty">' + label(tauri || demo ? 'loading' : 'unsupported') + '</p>';
    return;
  }
  selectedPaths = new Set(documentState.selection);
  if (floating) {
    app.innerHTML = inspector();
    return;
  }
  const items = visible(documentState.entries, query);
  if (selectionOnly && documentState.mode !== 'columns' && app.querySelector('.entries')) {
    syncSelection(items);
    layout.observe();
    return;
  }
  const active = document.activeElement;
  const focused = ['search','path-input'].includes(active?.id) ? '#' + active.id : null;
  const caret = active?.id === 'path-input' ? [active.selectionStart, active.selectionEnd] : null;
  const scrollTop = app.querySelector('.entries')?.scrollTop ?? 0;
  const scrollLeft = app.querySelector('.entries')?.scrollLeft ?? 0;
  const controls = '<div class="file-actions">' + fileActions() + '</div>';
  app.innerHTML = '<div class="file-window">' + launcher.bar(documentState.path) + '<div class="file-content">' + toolbar() + '<div class="workspace">' + side() + '<main><div class="folder-heading"><h1 title="' +
    attr(documentState.path) + '">' + escape(folderTitle(documentState.path)) + '</h1>' + controls + '</div>' + listing(items) + '</main>' +
    (documentState.inspector === 'docked' ? inspector() : '') + '</div>' + crumbs() + '<footer class="status">' + status(items) + '</footer></div></div>';
  layout.observe();
  const crumbBar = app.querySelector('.crumbs');
  if (crumbBar) crumbBar.scrollLeft = crumbBar.scrollWidth;
  const list = app.querySelector('.entries');
  if (list) { list.scrollTop = scrollTop; list.scrollLeft = scrollLeft; }
  if (focused) app.querySelector(focused)?.focus();
  if (caret) app.querySelector(focused)?.setSelectionRange(...caret);
  if (active?.classList.contains('entry')) {
    [...app.querySelectorAll('.entry')].find(element =>
      element.dataset.value === active.dataset.value && element.dataset.action === active.dataset.action
    )?.focus({ preventScroll: true });
  }
}
function notify(error) {
  clearTimeout(noticeTimer);
  message.textContent = t(String(error));
  message.hidden = false;
  noticeTimer = setTimeout(() => { message.hidden = true; }, 6000);
}
function send(name, value) {
  actionQueue = actionQueue.then(async () => {
    const oldPath = documentState?.path;
    if (typeof value === 'function') value = value();
    documentState = await invoke('dispatch', { action: name, value });
    const wasEditing = name === 'go' && pathDraft !== null;
    if (name === 'go' || oldPath !== documentState.path) pathDraft = null;
    if (oldPath !== documentState.path) { query = ''; selectionAnchor = null; }
    render(['select', 'selectMany', 'clear'].includes(name));
    if (wasEditing) {
      message.hidden = true;
      app.querySelector('.crumb-current')?.focus({preventScroll: true});
    }
    if (documentState.transfer_error) {
      const [entry, reason] = documentState.transfer_error;
      notify(entry + ' — ' + t(reason));
    }
    if (oldPath !== documentState.path) app.querySelector('.entries')?.scrollTo(0, 0);
  }).catch(error => {
    if (name === 'go' && pathDraft !== null) {
      const field = app.querySelector('#path-input');
      field?.setAttribute('aria-invalid', 'true');
      field?.focus();
    }
    notify(error);
  });
  return actionQueue;
}
function selectPaths(paths) {
  return send('selectMany', () => JSON.stringify(paths()));
}
function editFiles(name) {
  menuOpen = false;
  if (name !== 'paste') { send(name); return; }
  if (pasting) return;
  pasting = true;
  app.setAttribute('aria-busy', 'true');
  send('paste').finally(() => {
    pasting = false;
    app.removeAttribute('aria-busy');
  });
}
function selectRange(path) {
  const anchor = selectionAnchor ?? documentState.selected?.path ?? path;
  selectionAnchor = anchor;
  return selectPaths(() => {
    const paths = visible(documentState.entries, query).map(item => item.path);
    const start = paths.indexOf(anchor), end = paths.indexOf(path);
    return start < 0 || end < 0 ? [path] : paths.slice(Math.min(start, end), Math.max(start, end) + 1);
  });
}
function promptFor(name) {
  if (dialog.open) return;
  const selection = documentState.selected;
  const messageKey = name === 'trash' ? 'trashConfirm' : name === 'mkdir' ? 'newFolder' : name;
  document.querySelector('#dialog-title').textContent = t(messageKey);
  document.querySelector('#cancel').textContent = t('cancel');
  document.querySelector('#confirm').textContent = t('confirm');
  input.hidden = name === 'trash';
  input.setAttribute('aria-label', t(name === 'go' ? 'location' : 'name'));
  input.value = name === 'rename' ? selection.name : name === 'go' ? documentState.path : '';
  dialog.returnValue = '';
  dialog.showModal();
  if (input.hidden) document.querySelector('#cancel').focus();
  else { input.focus(); input.select(); }
  dialog.addEventListener('close', () => {
    if (dialog.returnValue === 'confirm') send(name, input.hidden ? undefined : input.value);
  }, { once: true });
}
app.addEventListener('click', event => {
  const pin = event.target.closest('button[data-rail]');
  if (pin) { launcher.handle(pin.dataset.rail, pin.dataset.pin, documentState.path).catch(notify); return; }
  const target = event.target.closest('button[data-action]');
  if (!target) return;
  const { action: name, value } = target.dataset;
  if (name === 'chooseLabel') { menuOpen = false; render(); chooseLabel([...selectedPaths]); return; }
  if (name === 'editPath' || name === 'go') { menuOpen = false; app.querySelector('.settings')?.remove(); editPath(); return; }
  if (name === 'customToolbar' || name === 'newWindow') {
    menuOpen = false; render();
    if (name === 'customToolbar') barEditor.open(); else openFileWindow();
    return;
  }
  if (name === 'toggleRail') { launcher.handle(name).catch(notify); return; }
  if (name === 'chooseHome' || name === 'resetHome') { launcher.setHome(null, name === 'chooseHome').catch(notify); return; }
  if (name === 'retryFont') { applyTypography(preferences, locale(), true); return; }
  if (['copy', 'cut', 'paste'].includes(name)) { editFiles(name); return; }
  if (name === 'ai') { showAi(); return; }
  if (name === 'remote') { showRemote(); return; }
  if (name === 'settings') { openPreferences(); return; }
  if (name === 'preferenceSection') {
    preferenceSection = value;
    render();
    app.querySelector('.preferences-side [aria-current]')?.focus();
    return;
  }
  if (name === 'actions') { menuOpen = !menuOpen; render(); return; }
  if (name === 'sidebar') { if (matchMedia('(min-width:761px)').matches) desktopSidebar = !desktopSidebar; else sidebarOpen = !sidebarOpen; render(); return; }
  if (name === 'sort') {
    sort = { field: value, asc: sort.field !== value || !sort.asc };
    render();
    app.querySelector('[data-action="sort"][data-value="' + value + '"]')?.focus();
    return;
  }
  if (name === 'select') {
    if (event.shiftKey) { lastPointer = null; selectRange(value); return; }
    selectionAnchor = value;
    if (event.metaKey || event.ctrlKey) {
      lastPointer = null;
      selectPaths(() => selectedPaths.has(value) ? [...selectedPaths].filter(path => path !== value) : [...selectedPaths, value]);
      return;
    }
    const now = performance.now();
    const double = event.detail && lastPointer?.value === value && now - lastPointer.time < 480;
    lastPointer = double || !event.detail ? null : { value, time: now };
    send(double ? 'open' : 'select', value);
    return;
  }
  if (name === 'child') {
    const child = documentState.selected?.path;
    if (child) send('navigate', child).then(() => send('select', value));
    return;
  }
  if (name === 'open') {
    if (documentState.selected) send('open', documentState.selected.path);
    return;
  }
  if (name === 'inspector' && documentState.inspector === 'floating') { send('float'); return; }
  menuOpen = false;
  if (name === 'navigate') sidebarOpen = false;
  if (['mkdir', 'rename', 'trash', 'go'].includes(name)) { render(); promptFor(name); return; }
  send(name, value);
});
app.addEventListener('submit', event => {
  if (event.target.matches('.address-line')) {
    event.preventDefault();
    send('go', event.target.querySelector('input').value);
    return;
  }
  if (!event.target.matches('.home-setting')) return;
  event.preventDefault();
  launcher.setHome(event.target.elements.homeFolder.value).catch(notify);
});
app.addEventListener('change', event => {
  const { preference } = event.target.dataset;
  if (!preference) return;
  savePreference(preference, event.target.value);
  app.querySelector('select[data-preference="' + preference + '"], input[data-preference="' + preference + '"]:checked')?.focus();
  if (tauri && isPreferences && preference === 'language') {
    tauri.window.getCurrentWindow().setTitle(document.title).catch(notify);
  }
});
app.addEventListener('input', event => {
  if (event.target.id === 'path-input') {
    pathDraft = event.target.value;
    event.target.removeAttribute('aria-invalid');
    return;
  }
  if (event.target.id !== 'search') return;
  query = event.target.value;
  const items = visible(documentState.entries, query);
  app.querySelector('.entries').outerHTML = listing(items);
  layout.observe();
  app.querySelector('.status').innerHTML = status(items);
  const visiblePaths = new Set(items.map(item => item.path));
  if ([...selectedPaths].some(path => !visiblePaths.has(path))) {
    selectPaths(() => [...selectedPaths].filter(path => visiblePaths.has(path)));
  }
});
input.addEventListener('keydown', event => {
  if (event.key === 'Enter' && !event.isComposing) {
    event.preventDefault();
    dialog.close('confirm');
  }
});
document.addEventListener('pointerdown', event => {
  if (pathDraft !== null && !event.target.closest('.address-line')) {
    pathDraft = null;
    app.querySelector('.crumbs').outerHTML = crumbs();
  }
  if (!event.target.closest('.launcher-rail')) launcher.dismiss();
  if (menuOpen && !event.target.closest('.settings-wrap')) {
    menuOpen = false;
    app.querySelector('.settings')?.remove();
    app.querySelector('[data-action=actions]')?.setAttribute('aria-pressed', 'false');
  }
});
document.addEventListener('keydown', event => {
  if (document.querySelector('dialog[open]') || !documentState || floating || isPreferences) return;
  if (event.isComposing) return;
  const key = event.key.toLowerCase();
  if ((event.ctrlKey || event.metaKey) && key === 'l') { event.preventDefault(); editPath(); return; }
  if (key === 'escape' && pathDraft !== null) {
    event.preventDefault(); pathDraft = null;
    app.querySelector('.crumbs').outerHTML = crumbs();
    app.querySelector('.crumb-current')?.focus();
    message.hidden = true;
    return;
  }
  if ((event.ctrlKey || event.metaKey) && !event.shiftKey && key === 'n') { event.preventDefault(); openFileWindow(); return; }
  if ((event.ctrlKey || event.metaKey) && key === ',') { event.preventDefault(); openPreferences(); return; }
  if (key === 'escape') launcher.dismiss();
  if (key === 'escape' && menuOpen) { menuOpen = false; render(); return; }
  if ((event.ctrlKey || event.metaKey) && key === 'f') { event.preventDefault(); app.querySelector('#search')?.focus(); return; }
  if (event.target.closest('input, select, textarea, [role=separator], [contenteditable=true]')) return;
  if ((event.ctrlKey || event.metaKey) && key === 'a') {
    event.preventDefault();
    selectPaths(() => visible(documentState.entries, query).map(item => item.path));
    return;
  }
  if (!demo && (event.ctrlKey || event.metaKey) && !event.altKey && !event.shiftKey && ['c','x','v'].includes(key)) {
    if (key === 'v' ? !documentState.clipboard_count : !selectedPaths.size) return;
    event.preventDefault();
    editFiles({c: 'copy', x: 'cut', v: 'paste'}[key]);
    return;
  }
  if ((event.ctrlKey || event.metaKey) && event.shiftKey && key === 'n' && !demo) {
    event.preventDefault();
    promptFor('mkdir');
    return;
  }
  if (key === 'f2' && !demo && documentState.selected) { event.preventDefault(); promptFor('rename'); }
  if (key === 'f5') { event.preventDefault(); send('refresh'); }
  if (event.altKey && ['arrowleft', 'arrowright', 'arrowup'].includes(key)) {
    event.preventDefault();
    if (key === 'arrowup') {
      const parent = documentState.crumbs.at(-2);
      if (parent) send('navigate', parent[0]);
    } else send(key === 'arrowleft' ? 'back' : 'forward');
  }
  const row = event.target.closest('[data-action=select]');
  if (row && key === 'enter') {
    event.preventDefault();
    send('open', row.dataset.value);
  }
  if (row && ['arrowdown', 'arrowup'].includes(key)) {
    event.preventDefault();
    const sibling = key === 'arrowdown' ? row.nextElementSibling : row.previousElementSibling;
    if (sibling?.matches('[data-action=select]')) {
      sibling.focus();
      if (event.shiftKey) {
        selectionAnchor ??= row.dataset.value;
        selectRange(sibling.dataset.value);
      }
    }
  }
});
window.addEventListener('storage', event => {
  if (demo && event.key === 'layer-demo-toolbar') { barEditor.load(); render(); }
  if (demo && event.key === 'layer-demo-labels' && documentState) send('refresh');
  if (event.key === 'strata-preferences') { loadPreferences(); applyPreferences(); render(); }
});
render();
if (isPreferences) { await launcher.load().catch(notify); render(); }
if (isPreferences && tauri) {
  await tauri.event.listen('preferences-section', ({ payload }) => {
    if (sectionIds.includes(payload)) { preferenceSection = payload; render(); }
  });
}
if (!isPreferences) try {
  if (tauri) {
    const owner = tauri.window.getCurrentWindow().label.replace(/^inspector-/, '');
    await tauri.event.listen('document-change-' + owner, ({payload}) => {
      if (floating || documentState?.inspector !== payload.inspector) { documentState = payload; render(); }
    });
    if (!floating) {
      installFileDrag(app, invoke, send, () => documentState, notify);
      await tauri.event.listen('files-changed', ({payload: [source, folders]}) => {
        if (!documentState) return;
        if (source !== owner && (folders.includes(documentState.path) ||
            documentState.columns.some(column => folders.includes(column.path)) ||
            documentState.entries.some(entry => entry.kind === 'folder' && folders.includes(entry.path)))) send('refresh');
        if (launcher.affectsPins(folders)) launcher.load().then(() => render()).catch(notify);
      });
      await tauri.event.listen('clipboard-count', ({payload}) => {
        if (documentState) { documentState.clipboard_count = payload; if (menuOpen) render(); }
      });
      await tauri.event.listen('toolbar-change', ({payload}) => { barEditor.load(payload); render(); });
    }
  }
  if (!floating && (tauri || demo)) await launcher.load().catch(notify);
  barEditor.load(launcher.toolbar());
  layout.load(launcher.layout());
  documentState = demo && params.has('folder') ? await invoke('dispatch', { action: 'go', value: params.get('folder') }) : await invoke('snapshot');
  render();
} catch (error) { notify(error); }
