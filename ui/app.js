import { applyTypography, sizes, families, fontStatus, fontWeights, effectiveWeight } from './typography.js';
import { toolbarEditor } from './toolbar.js';
import { installFileDrag } from './file-drag.js';
import { showContextMenu } from './context-menu.js';
import { layoutControls, listFields, sizeControls } from './layout.js';
import { createLauncher } from './launcher.js';
import { labels } from './labels.js';
import { icon, folderIcon, colorLabels } from './icons.js';
import { aiPanel } from './ai.js';
import { remoteBrowser } from './remote.js';
import { remoteLibrary } from './remote-library.js';
import { windowBar } from './window-bar.js';
import { viewerGlyphs, viewerListing, loadViewerMedia, updateViewerListing } from './viewer.js';
import { createViewerThumbnails, viewerTileArtwork } from './viewer-thumbnails.js';
import { observePreferencesSize } from './preferences-fit.js';

const params = new URLSearchParams(location.search);
const isPreferences = params.get('panel') === 'preferences';
const isAiWindow = params.get('panel') === 'ai';
const sectionIds = ['theme', 'language', 'ai', 'server', 'launcher'];
let pendingBookmark = params.get('bookmark');
let preferenceSection = sectionIds.includes(params.get('section')) ? params.get('section') : 'theme';
const floating = params.get('panel') === 'inspector';
const demo = params.has('demo') && !window.__TAURI__;
const tauri = window.__TAURI__;
const fileWindowChrome = Boolean(tauri || (demo && window.opener));
const invoke = tauri?.core.invoke ?? (demo ? (await import('./demo.js')).demoInvoke : async () => { throw 'unsupported'; });
const app = document.querySelector('#app');
const refreshThumbnails = createViewerThumbnails(invoke);
const dialog = document.querySelector('#dialog');
const input = document.querySelector('#dialog-input');
const message = document.querySelector('#status');
const html = document.documentElement;
let preferences = { theme: 'system', language: 'system', font: 'system', fontSize: '13', fontWeight: '400', alternatingRows: false };
let sidebarOpen = false;
let serverBookmarks = [];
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
  html.toggleAttribute('data-alternating-rows', preferences.alternatingRows === true);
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
      if (folders && documentState.mode !== 'list') return folders;
      const value = item => sort.field === 'permissions'
        ? item.permissions?.bits ?? (item.permissions ? Number(item.permissions.readonly) : null)
        : item[sort.field];
      if (sort.field !== 'name' && documentState.mode === 'list') {
        const missing = Number(value(a) == null) - Number(value(b) == null);
        if (missing) return missing;
      }
      const sortText = entry => sort.field === 'kind' ? t(entry.kind) :
        sort.field === 'color_label' ? t('label_' + (entry.color_label || 'none')) : entry.name;
      const comparison = ['name', 'kind', 'color_label'].includes(sort.field) ? collator.compare(sortText(a), sortText(b)) :
        (value(a) ?? -1) - (value(b) ?? -1);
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
function directoryHeading() {
  const media = {
    local: ['root', 'localMedia'],
    network: ['network', 'networkMedia'],
    removable: ['removableDrive', 'removableMedia']
  };
  const [glyph, description] = media[documentState.media] ?? ['root', 'storageMedia'];
  const caption = label(description);
  return '<div class="folder-title"><span class="folder-media" role="img" aria-label="' + caption + '" title="' +
    caption + '">' + icon(glyph) + '</span><h1 title="' + attr(documentState.path) + '">' +
    escape(folderTitle(documentState.path)) + '</h1></div>';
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
    places.filter(p => ['root', 'workspace'].includes(p.label)).map(placeButton).join('') +
    (tauri ? '<div class="group-title">' + label('remoteBookmarks') + '</div>' +
      serverBookmarks.map(bookmark => '<button class="place" ' + action('serverBookmark', bookmark.id) + ' title="' +
        attr(bookmark.name) + '">' + icon('network') + '<span>' + escape(bookmark.name) + '</span></button>').join('') +
      '<button class="place" ' + action('remote') + '>' + icon('network') + '<span>' + label('server') + '</span></button>' +
      '<button class="place" ' + action('transferQueue') + '>' + icon('transferQueue') + '<span>' + label('remoteQueue') + '</span></button>' : '') +
    '</nav>' + layout.separator('sidebar', label('sidebarWidth')) + '</aside>';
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
function desktopBar(title, actions) {
  return windowBar({ title, closeLabel: label('closeWindow'), actions, draggable: Boolean(tauri) });
}
function preferencesView() {
  const sections = [['theme', 'appearance'], ['language', 'language'], ['ai', 'ai'], ['server', 'network'], ['launcher', 'rail']];
  const values = preferenceSection === 'theme'
    ? ['system', 'light', 'dark'].map(key => [key, t(key)])
    : [['system', t('system')], ['ja', '日本語'], ['en', 'English'], ['zh-CN', '简体中文']];
  document.title = t('settings') + ' · Layer';
  return desktopBar(label('settings')) + '<div class="preferences-layout"><nav class="preferences-side" aria-label="' + label('settings') + '">' +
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
    (preferenceSection === 'theme' ? '<label><input type="checkbox" data-preference="alternatingRows"' +
      (preferences.alternatingRows === true ? ' checked' : '') + '><span>' + label('alternatingRows') + '</span></label>' : '') +
    '</fieldset>' + (preferenceSection === 'theme' ? typographySettings() : '')) + '</main></div>';
}
async function openPreferences(section = null, bookmarkId = null) {
  if (tauri) {
    try { await invoke('open_preferences', { language: locale(), section, bookmarkId }); } catch (error) { notify(error); }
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
const aiRoot = document.createElement('section');
aiRoot.id = 'ai-panel';
const serverRoot = panelRoot('remote-dialog');
const remotePanels = remoteLibrary(invoke, t, notify);
async function reloadServerBookmarks() {
  serverBookmarks = await invoke('remote_bookmarks');
  if (documentState) render();
}
async function openServerBookmark(id) {
  if (await invoke('remote_use_bookmark', { id })) await showRemote();
  else await openPreferences('server', id);
}
const showRemote = remoteBrowser(demo ? async command => {
  if (command === 'remote_status') return null;
  throw 'unsupported';
} : invoke, locale, t, serverRoot, isPreferences, () => openPreferences('server'), remotePanels.open);
const showAi = aiPanel(demo ? async command => {
  if (command === 'ai_status') return {};
  throw 'aiNetwork';
} : invoke, locale, aiRoot, {
  configure: isPreferences,
  openSettings: () => openPreferences('ai'),
  settingsLabel: () => t('settings'),
  closeLabel: () => label('closeWindow')
});
function closeCurrentWindow() {
  if (tauri) tauri.window.getCurrentWindow().close().catch(notify);
  else window.close();
}

function openAiWindow() {
  if (demo) window.open('?demo&panel=ai', 'layerAI', 'popup,width=660,height=410')?.focus();
  else invoke('open_ai_window').catch(notify);
}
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
  for (const mode of ['grid','list','columns','viewer','viewerGrid']) controls[mode] = button(mode, mode, { name: 'mode', value: mode, pressed: documentState.mode === mode });
  return '<header class="toolbar"' + (tauri ? ' data-tauri-drag-region="deep"' : '') + '>' + barEditor.keys().map(key => controls[key]).join('') + '</header>';
}
function openFileWindow() {
  if (demo) window.open('?demo&folder=' + encodeURIComponent(documentState.path), '_blank');
  else invoke('new_file_window').catch(notify);
}
const mac = /Mac/.test(navigator.platform);
const windows = /Win/.test(navigator.platform);
const listKey = name => ({ size: 'bytes', colorLabel: 'color_label' }[name] ?? name);

app.addEventListener('list-columns-change', () => {
  if (!layout.fields().some(name => listKey(name) === sort.field)) {
    const field = listKey(layout.fields()[0]);
    sort = { field, asc: !['modified', 'bytes'].includes(field) };
  }
  render();
});
function previewItem(item) {
  const preview = document.createElement('dialog');
  preview.id = 'item-preview';
  preview.className = 'window-dialog';
  preview.setAttribute('aria-labelledby', 'preview-title');
  const content = documentState.preview ?? [t(item.kind), size(item.bytes), date(item.modified), item.path].join('\n');
  preview.innerHTML = windowBar({ title: escape(item.name), titleId: 'preview-title', closeLabel: label('closeDialog') }) +
    '<div class="window-dialog-body"><pre>' + escape(content) + '</pre></div>';
  preview.addEventListener('close', () => preview.remove(), { once: true });
  document.body.append(preview);
  preview.showModal();
}
function openContext(event) {
  lastPointer = null;
  const heading = event.target.closest('.list-head');
  if (heading) {
    const fields = layout.fields();
    const choices = listFields.map(field => ({
      title: t(field), checked: fields.includes(field), disabled: fields.length === 1 && fields[0] === field,
      run: () => layout.toggle(field)
    }));
    showContextMenu(event, choices, t('listFields'), event.target.closest('button') ?? heading, notify);
    return true;
  }
  const row = event.target.closest('.entry[data-value]');
  if (!row) return false;
  const path = row.dataset.value;
  const directory = row.closest('[data-folder]')?.dataset.folder ?? documentState.path;
  const entries = directory === documentState.path ? documentState.entries : documentState.columns.find(c => c.path === directory)?.entries;
  const item = entries?.find(entry => entry.path === path);
  if (!item) return false;
  const paths = directory === documentState.path && selectedPaths.has(path) ? [...selectedPaths] : [path];
  const single = paths.length === 1;
  if (directory !== documentState.path) send('navigate', directory);
  if (directory !== documentState.path || !selectedPaths.has(path)) send('select', path);
  const run = (command, value) => send(command, value, paths);
  const choice = (key, execute, enabled = true) => ({
    title: t(key), glyph: ['trash', 'share', 'tags'].includes(key) ? key : null, disabled: !enabled,
    run: async () => {
      await actionQueue;
      if (documentState.path !== directory || !paths.every(p => documentState.entries.some(entry => entry.path === p))) throw 'missing';
      return execute();
    }
  });
  const count = single ? item.name : t('count').replace('{n}', paths.length);
  const colors = new Set(entries.filter(entry => paths.includes(entry.path)).map(entry => entry.color_label));
  const setColor = color => send('setLabel', JSON.stringify({ paths, color }));
  const items = [
    choice('open', () => run('open', path), single && (!demo || item.kind === 'folder')),
    {title: t('openWith'), disabled: demo || !single || item.kind !== 'file', children: [
      choice('defaultApp', () => run('open', path)), choice('chooseApp', () => invoke('open_with', {path}))
    ]},
    choice('reveal', () => run('reveal'), single && !demo), null,
    choice('trash', () => promptFor('trash', paths), documentState.trash && !demo), null,
    choice('getInfo', () => documentState.inspector === 'floating' ? run('float') : run('dock'), single),
    choice('editPermissions', () => editPermissions(documentState.entries.find(entry => entry.path === path)), single && !demo && Boolean(item.permissions)),
    choice('rename', () => promptFor('rename', paths), single && !demo),
    {...choice('compress', () => run('archive'), !demo), title: t('compress').replace('{name}', () => count)},
    choice('duplicate', () => run('duplicate'), !demo),
    choice('alias', () => run('alias'), !demo),
    choice('quickLook', () => mac && !demo ? run('quickLook') : previewItem(item), single),
    choice('copy', () => run('copy'), !demo), null,
    choice('share', () => invoke('share_items', {paths}), !demo && (mac || entries.filter(e => paths.includes(e.path)).every(e => e.kind === 'file')) && (!windows || single)), null,
    {colors: colorLabels.map(color => ({
      title: t('label_' + color), color, checked: colors.size === 1 && colors.has(color), run: () => setColor(color)
    }))},
    choice('tags', () => chooseLabel(paths)), null,
    {title: t('quickActions'), glyph: 'settings', children: [choice('copyPath', () => navigator.clipboard.writeText(paths.join('\n')))]},
    {title: t('services'), glyph: 'more', disabled: demo || !single, children: [choice('terminal', () => run('terminal'))]}
  ];
  showContextMenu(event, items, count, row, notify);
  return true;
}
function bookmarkContext(event) {
  const button = event.target.closest('[data-action=serverBookmark]');
  const bookmark = button && serverBookmarks.find(item => item.id === button.dataset.value);
  if (!bookmark) return false;
  showContextMenu(event, [
    { title: t('rename'), run: () => remotePanels.editBookmark(bookmark) },
    { title: t('remoteBookmarkRemove'), run: () => remotePanels.editBookmark(bookmark, true) }
  ], bookmark.name, button, notify);
  return true;
}
app.addEventListener('contextmenu', event => {
  if (!bookmarkContext(event) && !openContext(event) && event.target.closest('.toolbar')) { event.preventDefault(); barEditor.open(); }
});
app.addEventListener('click', event => {
  if (event.ctrlKey && event.button === 0 && (mac || event.target.closest('.list-head')) && (bookmarkContext(event) || openContext(event))) {
    event.stopImmediatePropagation();
  }
}, true);
app.addEventListener('keydown', event => {
  if ((event.key === 'ContextMenu' || (event.key === 'F10' && event.shiftKey)) && (bookmarkContext(event) || openContext(event))) event.stopPropagation();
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
  dialog.innerHTML = windowBar({ title: label('colorLabel'), titleId: 'label-title', closeLabel: label('closeDialog') }) +
    '<div class="window-dialog-body label-options">' +
    ['none', ...colorLabels].map(color => '<button type="button" data-color="' + color + '" aria-pressed="' + (color === common) +
      '" aria-label="' + label('label_' + color) + '" title="' + label('label_' + color) + '"><i aria-hidden="true"></i></button>').join('') + '</div>';
  dialog.onclick = event => {
    const choice = event.target.closest('button[data-color]');
    if (!choice) return;
    dialog.close();
    send('setLabel', JSON.stringify({paths, color: choice.dataset.color}));
  };
  dialog.showModal();
  (dialog.querySelector('[aria-pressed=true]') || dialog.querySelector('[data-color=none]')).focus();
}
const permissionGroups = ['permissionOwner', 'permissionGroup', 'permissionOthers'];
const permissionActions = ['permissionRead', 'permissionWrite', 'permissionExecute'];
function permissionsText(permissions) {
  if (!permissions) return '—';
  if (permissions.kind === 'readonly') return t(permissions.readonly ? 'fileReadonly' : 'fileReadonlyOff');
  const {bits} = permissions;
  return [6, 3, 0].map((shift, i) => {
    const ordinary = (bits >> shift) & 7;
    const special = bits & (0o4000 >> i);
    const execute = special ? (ordinary & 1 ? (i === 2 ? 't' : 's') : (i === 2 ? 'T' : 'S'))
      : (ordinary & 1 ? 'x' : '-');
    return (ordinary & 4 ? 'r' : '-') + (ordinary & 2 ? 'w' : '-') + execute;
  }).join('');
}
function editPermissions(item) {
  const expected = item?.permissions;
  if (!expected) { notify('unsupported'); return; }
  const editor = document.createElement('dialog');
  editor.id = 'permissions-editor';
  editor.className = 'window-dialog';
  editor.setAttribute('aria-labelledby', 'permissions-title');
  const readonly = expected.kind === 'readonly';
  const options = readonly ? '<label><input type="checkbox" name="mode" value="1"' + (expected.readonly ? ' checked' : '') + '> ' + label('fileReadonly') + '</label>'
    : '<table><thead><tr><td></td>' + permissionActions.map(key => '<th scope="col">' + label(key) + '</th>').join('') + '</tr></thead><tbody>' +
      permissionGroups.map((group, index) => '<tr><th scope="row">' + label(group) + '</th>' + permissionActions.map((operation, bit) => {
        const mask = 1 << (8 - index * 3 - bit);
        return '<td><input type="checkbox" name="mode" value="' + mask + '" aria-label="' + label(group) + ' · ' + label(operation) + '"' +
          (expected.bits & mask ? ' checked' : '') + '></td>';
      }).join('') + '</tr>').join('') + '</tbody></table>';
  editor.innerHTML = windowBar({ title: label('permissions'), titleId: 'permissions-title', closeLabel: label('closeDialog') }) +
    '<form class="window-dialog-body"><p dir="auto">' + escape(item.name) + '</p>' + options +
    '<div class="dialog-actions"><button type="button" data-cancel>' + label('cancel') + '</button><button type="submit">' + label('save') + '</button></div></form>';
  const form = editor.querySelector('form');
  form.querySelector('[data-cancel]').onclick = () => editor.close();
  form.onsubmit = event => {
    event.preventDefault();
    const value = new FormData(form).getAll('mode').reduce((bits, permission) => bits | Number(permission), 0);
    editor.close();
    if (value === (readonly ? Number(expected.readonly) : expected.bits & 0o777)) return;
    send('setPermissions', JSON.stringify({expected, value}), [item.path]);
  };
  editor.addEventListener('close', () => editor.remove(), { once: true });
  document.body.append(editor);
  editor.showModal();
}
function row(item, view = 'list', behavior = 'select', current = false) {
  const active = current || selectedPaths.has(item.path);
  const viewerTile = view === 'viewer-tile';
  const glyph = viewerTile && viewerGlyphs[item.viewer_kind];
  const artwork = glyph ? icon(glyph) : entryIcon(item, view === 'tile' || viewerTile);
  const name = '<span class="item-name">' + (viewerTile ? viewerTileArtwork(item, artwork, attr) : artwork) + '<span>' +
    (colorLabels.includes(item.color_label) ? '<i class="label-dot" data-color="' + item.color_label + '" aria-label="' + label('label_' + item.color_label) + '"></i>' : '') + escape(item.name) + '</span></span>';
  const cells = view !== 'list' ? name : layout.fields().map(field => {
    if (field === 'name') return name;
    const text = field === 'permissions' ? permissionsText(item.permissions) :
      field === 'modified' ? date(item.modified) : field === 'size' ? size(item.bytes) :
      field === 'kind' ? t(item.kind) : item.color_label ? t('label_' + item.color_label) : '—';
    return '<span class="' + field + '">' + escape(text) + '</span>';
  }).join('');
  return '<button class="entry ' + view + '" ' + action(behavior, item.path) + (behavior === 'select' && !demo ? ' draggable="true" data-entry-kind="' + attr(item.kind) + '"' : '') +
    ' aria-pressed="' + active + '" aria-label="' + attr(item.name) + '" title="' + attr(item.name + (item.color_label ? ' · ' + t('label_' + item.color_label) : '')) + '">' + cells + '</button>';
}
function listing(items) {
  if (documentState.mode === 'viewerGrid') {
    return '<div class="entries viewer-grid" role="group" aria-label="' + label('viewerGrid') + '">' +
      (items.map(item => row(item, 'viewer-tile')).join('') || '<p class="empty">' + label('empty') + '</p>') + '</div>';
  }
  if (documentState.mode === 'viewer') {
    return viewerListing(items, documentState, { escape, attr, label, button, row, date, size });
  }
  if (documentState.mode === 'columns') {
    const parent = documentState.columns.find(column => column.path !== documentState.selected?.path);
    const child = documentState.columns.find(column => column.path === documentState.selected?.path);
    const column = (path, content) => '<section class="column" data-folder="' + attr(path) + '"><h2 title="' + attr(path) + '">' + escape(folderTitle(path)) + '</h2><div class="column-body">' +
      (content || '<p class="empty">' + label('empty') + '</p>') + '</div>' + layout.separator('column', label('columnWidth') + ' · ' + attr(folderTitle(path))) + '</section>';
    return '<div class="entries columns">' + (parent ? column(parent.path, visible(parent.entries).filter(item => item.kind === 'folder')
      .map(item => row(item, 'compact', 'navigate', item.path === documentState.path)).join('')) : '') +
      column(documentState.path, items.map(item => row(item, 'compact')).join('')) +
      (child ? column(child.path, visible(child.entries).map(item => row(item, 'compact', item.kind === 'folder' ? 'navigate' : 'child')).join('')) : '') + '</div>';
  }
  if (documentState.mode === 'grid') {
    return '<div class="entries grid-items">' + (items.map(item => row(item, 'tile')).join('') || '<p class="empty">' + label('empty') + '</p>') + '</div>';
  }
  const head = layout.fields().map(name => {
    const field = listKey(name);
    const direction = sort.field === field ? (sort.asc ? 'ascending' : 'descending') : '';
    const caption = label(name) + (direction ? ' · ' + label(direction) : '');
    return '<div class="list-heading ' + name + '" data-field="' + name + '"><button type="button" ' + action('sort', field) +
      ' aria-label="' + caption + '" title="' + caption + '" data-direction="' + direction + '"><span>' + label(name) + '</span>' +
      (direction ? icon('chevron') : '') + '</button>' + layout.separator(name, label('columnWidth') + ' · ' + label(name)) + '</div>';
  }).join('');
  return '<div class="entries list-entries"><div class="list-table"><div class="list-head" role="group" aria-label="' +
    label('list') + '">' + head + '</div><div class="list-body">' +
    (items.map(item => row(item)).join('') || '<p class="empty">' + label('empty') + '</p>') + '</div></div></div>';
}
function inspector() {
  const item = documentState.selected;
  const controls = (demo ? '' : button('float')) + button('close', 'close', { name: 'inspector' });
  const fields = item ? [['kind', t(item.kind)], ['location', folderTitle(documentState.path)],
    ['modified', date(item.modified)], ['size', size(item.bytes)]] : [];
  if (item?.color_label) fields.push(['colorLabel', t('label_' + item.color_label)]);
  return '<aside class="inspector">' + (floating ? '' : layout.separator('inspector', label('inspectorWidth'))) +
    '<div class="inspector-body">' + (floating ? '' : '<div class="panel-bar"><h2>' + label('inspector') + '</h2>' + controls + '</div>') +
    (item ? '<div class="item-preview"><div class="large-icon">' + entryIcon(item) + '</div><h3>' + escape(item.name) + '</h3></div>' +
      '<dl>' + fields.map(([key, value]) => '<dt>' + label(key) + '</dt><dd>' + escape(value) + '</dd>').join('') + '</dl>' +
      (documentState.preview == null ? '' : '<section class="text-preview"><h2>' + label('preview') + '</h2><pre>' + escape(documentState.preview) + '</pre></section>') :
      '<div class="panel-empty">' + icon('inspector') + '<p>' + (selectedPaths.size > 1 ? selectionCount() : label('noSelection')) + '</p></div>') + '</div></aside>';
}
function syncSelection(items) {
  if (documentState.mode === 'viewer') updateListing(items);
  for (const entry of app.querySelectorAll('[data-action="select"]')) {
    entry.setAttribute('aria-pressed', String(selectedPaths.has(entry.dataset.value)));
  }
  const panel = app.querySelector('.inspector');
  if (panel) panel.outerHTML = inspector();
  updateStatus(items);
  const tools = app.querySelector('.file-actions');
  if (tools) tools.innerHTML = fileActions();
}
function selectionCount() {
  return t('selected').replace('{n}', new Intl.NumberFormat(locale()).format(selectedPaths.size));
}
function itemCount(items) {
  return t('count').replace('{n}', new Intl.NumberFormat(locale()).format(items.length));
}
function updateStatus(items) {
  app.querySelector('.status-selection').textContent = selectedPaths.size ? selectionCount() : '';
  app.querySelector('.status-count').textContent = itemCount(items);
}
function status(items) {
  const control = sizeControls[documentState.mode];
  const slider = control ? '<input id="' + control.id + '" type="range" min="' + control.min + '" max="' + control.max +
    '" step="1" value="' + layout.size(control.field) + '" title="' + label(control.field) +
    '" aria-label="' + label(control.field) + '">' : '';
  return '<span class="status-selection">' + (selectedPaths.size ? escape(selectionCount()) : '') +
    '</span><span class="status-end"><span class="status-count">' + escape(itemCount(items)) + '</span>' + slider + '</span>';
}
function fileActions() {
  const selected = !!documentState.selected;
  return button('open', 'open', { disabled: !selected }) + button('refresh') +
    (demo ? '' : button('newFolder', 'newFolder', { name: 'mkdir' }) + button('rename', 'rename', { disabled: !selected }) +
      (documentState.trash ? button('trash', 'trash', { disabled: !selected }) : '')) + fileMenu();
}
function listingScroll(list) {
  if (!list) return null;
  return {
    left: list.scrollLeft,
    top: (list.querySelector('.list-body') || list).scrollTop,
    columns: new Map([...list.querySelectorAll('.column')].map(column =>
      [column.dataset.folder, column.querySelector('.column-body').scrollTop]))
  };
}
function restoreListingScroll(list, position) {
  if (!list || !position) return;
  list.scrollLeft = position.left;
  const vertical = list.querySelector('.list-body') || list;
  vertical.scrollTop = position.top;
  for (const column of list.querySelectorAll('.column')) {
    column.querySelector('.column-body').scrollTop = position.columns.get(column.dataset.folder) ?? 0;
  }
}
function render(selectionOnly = false, preserveScroll = true) {
  if (isAiWindow) {
    if (!aiRoot.isConnected) app.replaceChildren(aiRoot);
    showAi().catch(notify);
    return;
  }
  if (isPreferences) {
    for (const field of app.querySelectorAll('input[type=password]')) field.value = '';
    app.innerHTML = preferencesView();
    fontFeedback();
    const host = app.querySelector('.connection-editor');
    if (host) {
      const ai = preferenceSection === 'ai';
      host.append(ai ? aiRoot : serverRoot);
      const id = ai ? null : pendingBookmark;
      if (!ai) pendingBookmark = null;
      (ai ? showAi() : showRemote(id)).catch(notify);
    }
    return;
  }
  if (!documentState) {
    const bar = floating ? desktopBar(label('inspector')) : fileWindowChrome ? desktopBar('Layer') : '';
    app.innerHTML = bar + '<p class="empty">' + label(tauri || demo ? 'loading' : 'unsupported') + '</p>';
    return;
  }
  selectedPaths = new Set(documentState.selection);
  if (floating) {
    app.innerHTML = desktopBar(label('inspector'), button('dock')) + inspector();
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
  const previousListing = app.querySelector('.entries');
  const scroll = preserveScroll ? listingScroll(previousListing) : null;
  const viewerClass = { viewer: 'viewer', viewerGrid: 'viewer-grid' }[documentState.mode];
  const revealTile = viewerClass && (!preserveScroll || !previousListing?.classList.contains(viewerClass));
  const controls = '<div class="file-actions">' + fileActions() + '</div>';
  const titlebar = fileWindowChrome ? desktopBar('Layer') : '';
  app.innerHTML = titlebar + '<div class="file-window">' + launcher.bar(documentState.path) + '<div class="file-content">' + toolbar() + '<div class="workspace">' + side() + '<main><div class="folder-heading">' + directoryHeading() + controls + '</div>' + listing(items) + '</main>' +
    (documentState.inspector === 'docked' ? inspector() : '') + '</div>' + crumbs() + '<footer class="status">' + status(items) + '</footer></div></div>';
  layout.observe();
  loadViewerMedia(app.querySelector('.viewer'), invoke);
  refreshThumbnails(app);
  const crumbBar = app.querySelector('.crumbs');
  if (crumbBar) crumbBar.scrollLeft = crumbBar.scrollWidth;
  restoreListingScroll(app.querySelector('.entries'), scroll);
  if (revealTile) app.querySelector('.viewer-tile[aria-pressed=true]')?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
  if (focused) app.querySelector(focused)?.focus();
  if (caret) app.querySelector(focused)?.setSelectionRange(...caret);
  if (active?.classList.contains('entry')) {
    [...app.querySelectorAll('.entry')].find(element =>
      element.dataset.value === active.dataset.value && element.dataset.action === active.dataset.action
    )?.focus({ preventScroll: true });
  }
}
// Keep toolbar and breadcrumb DOM nodes alive during background changes, including IME composition.
function renderFolderUpdate() {
  const list = app.querySelector('.entries');
  if (!list) { render(); return; }
  const scroll = listingScroll(list);
  const focused = document.activeElement?.closest('.entry');
  const items = visible(documentState.entries, query);
  selectedPaths = new Set(documentState.selection);
  if (documentState.mode !== 'viewer') updateListing(items);
  const updated = app.querySelector('.entries');
  if (documentState.mode !== 'viewer') restoreListingScroll(updated, scroll);
  if (focused) [...updated.querySelectorAll('.entry')].find(entry =>
    entry.dataset.action === focused.dataset.action && entry.dataset.value === focused.dataset.value)?.focus({preventScroll: true});
  syncSelection(items);
  layout.observe();
}

function listenForFolderUpdates(owner) {
  let pending = false, running = false, interacting = false, dragging = false;
  async function flush() {
    if (running || interacting || dragging || !pending) return;
    running = true;
    try {
      do {
        pending = false;
        await send('refreshWatched');
      } while (pending && !interacting && !dragging);
    } finally { running = false; }
  }
  window.addEventListener('pointerdown', () => { interacting = true; }, true);
  for (const type of ['pointerup', 'pointercancel', 'blur']) {
    window.addEventListener(type, () => { interacting = false; flush(); });
  }
  app.addEventListener('dragstart', () => { dragging = true; });
  app.addEventListener('dragend', () => { dragging = false; flush(); });
  return tauri.event.listen('folder-invalidated', () => { pending = true; flush(); },
    { target: {kind: 'WebviewWindow', label: owner} });
}

function notify(error) {
  clearTimeout(noticeTimer);
  message.textContent = t(String(error));
  message.hidden = false;
  noticeTimer = setTimeout(() => { message.hidden = true; }, 6000);
}
function send(name, value, targets) {
  actionQueue = actionQueue.then(async () => {
    const oldPath = documentState?.path;
    if (typeof value === 'function') value = value();
    documentState = await invoke('dispatch', { action: name, value, targets });
    const wasEditing = name === 'go' && pathDraft !== null;
    if (name === 'go' || oldPath !== documentState.path) pathDraft = null;
    const navigated = oldPath !== documentState.path;
    if (navigated) { query = ''; selectionAnchor = null; }
    if (name === 'refreshWatched' && !navigated) renderFolderUpdate();
    else render(['select', 'selectMany', 'clear'].includes(name), !navigated);
    if (wasEditing) {
      message.hidden = true;
      app.querySelector('.crumb-current')?.focus({preventScroll: true});
    }
    if (documentState.transfer_error) {
      const [entry, reason] = documentState.transfer_error;
      const recovery = 'moveRecovery\n';
      const detail = reason.startsWith(recovery)
        ? t('moveRecovery') + ' ' + reason.slice(recovery.length) : t(reason);
      notify(entry + ' — ' + detail);
    }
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
function promptFor(name, paths) {
  if (dialog.open) return;
  const selection = documentState.selected;
  const messageKey = name === 'trash' ? 'trashConfirm' : name === 'mkdir' ? 'newFolder' : name;
  dialog.querySelector('.window-bar')?.remove();
  dialog.insertAdjacentHTML('afterbegin', windowBar({
    title: label(messageKey), titleId: 'dialog-title', closeLabel: label('closeDialog')
  }));
  document.querySelector('#cancel').textContent = t('cancel');
  document.querySelector('#confirm').textContent = t('confirm');
  input.hidden = name === 'trash';
  input.setAttribute('aria-label', t(name === 'go' ? 'location' : 'name'));
  input.value = name === 'rename' ? (paths ? documentState.entries.find(e => e.path === paths[0]).name : selection.name) : name === 'go' ? documentState.path : '';
  dialog.returnValue = '';
  dialog.showModal();
  if (input.hidden) document.querySelector('#cancel').focus();
  else { input.focus(); input.select(); }
  dialog.addEventListener('close', () => {
    if (dialog.returnValue === 'confirm') send(name, input.hidden ? undefined : input.value, paths);
  }, { once: true });
}
function openListingEntry(path) {
  if (documentState.mode === 'viewerGrid' && documentState.entries.find(item => item.path === path)?.kind === 'file') {
    return send('mode', 'viewer', [path]);
  }
  return send('open', path);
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
  if (name === 'ai') { openAiWindow(); return; }
  if (name === 'viewerStep') { send('select', value); return; }
  if (name === 'remote') { showRemote().catch(notify); return; }
  if (name === 'serverBookmark') { openServerBookmark(value).catch(notify); return; }
  if (name === 'transferQueue') { remotePanels.open(); return; }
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
    sort = { field: value, asc: sort.field === value ? !sort.asc : !['modified', 'bytes'].includes(value) };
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
    if (double) openListingEntry(value);
    else send('select', value);
    return;
  }
  if (name === 'child') {
    const child = documentState.selected?.path;
    if (child) send('navigate', child).then(() => send('select', value));
    return;
  }
  if (name === 'open') {
    const path = value ?? documentState.selected?.path;
    if (path) send('open', path);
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
  const checkbox = event.target.type === 'checkbox';
  savePreference(preference, checkbox ? event.target.checked : event.target.value);
  app.querySelector('select[data-preference="' + preference + '"], input[data-preference="' + preference + '"]:is(:checked, [type=checkbox])')?.focus();
  if (tauri && isPreferences && preference === 'language') {
    tauri.window.getCurrentWindow().setTitle(document.title).catch(notify);
  }
});
function updateListing(items) {
  const current = app.querySelector('.entries');
  if (current.classList.contains('viewer')) {
    updateViewerListing(current, listing(items));
    loadViewerMedia(current, invoke);
  } else {
    current.outerHTML = listing(items);
  }
  refreshThumbnails(app);
}
app.addEventListener('input', event => {
  if (event.target.id === 'path-input') {
    pathDraft = event.target.value;
    event.target.removeAttribute('aria-invalid');
    return;
  }
  if (event.target.id !== 'search') return;
  query = event.target.value;
  const items = visible(documentState.entries, query);
  updateListing(items);
  layout.observe();
  updateStatus(items);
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
document.addEventListener('click', event => {
  const button = event.target.closest('button[data-window-close]');
  if (!button || button.disabled) return;
  const modal = button.closest('dialog');
  if (modal) modal.close('cancel');
  else closeCurrentWindow();
});
document.addEventListener('keydown', event => {
  if (event.defaultPrevented || event.isComposing || document.querySelector('dialog[open]')) return;
  const key = event.key.toLowerCase();
  const closeShortcut = (mac ? event.metaKey : event.ctrlKey) && key === 'w' && !event.altKey && !event.shiftKey;
  if ((isAiWindow && key === 'escape') || (app.querySelector('.window-bar') && closeShortcut)) {
    event.preventDefault();
    closeCurrentWindow();
    return;
  }
  if (!documentState || floating || isPreferences) return;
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
  if (event.target.closest('input, select, textarea, audio, video, [role=separator], [contenteditable=true]')) return;
  if (documentState.mode === 'viewer' && ['arrowleft', 'arrowright'].includes(key) && !event.altKey && !event.ctrlKey && !event.metaKey) {
    const items = visible(documentState.entries, query);
    const index = items.findIndex(item => item.path === documentState.selected?.path);
    const target = items[index + (key === 'arrowleft' ? -1 : 1)];
    if (target) { event.preventDefault(); send('select', target.path); }
    return;
  }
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
    openListingEntry(row.dataset.value);
  }
  if (row?.closest('.viewer-grid') && ['arrowleft', 'arrowright', 'arrowup', 'arrowdown'].includes(key)) {
    event.preventDefault();
    const grid = row.parentElement;
    const direction = key === 'arrowleft' || key === 'arrowup' ? -1 : 1;
    const distance = key === 'arrowleft' || key === 'arrowright' ? 1 : getComputedStyle(grid).gridTemplateColumns.split(' ').length;
    const target = grid.children[[...grid.children].indexOf(row) + direction * distance];
    if (target?.matches('[data-action=select]')) {
      target.focus();
      if (event.shiftKey) {
        selectionAnchor ??= row.dataset.value;
        selectRange(target.dataset.value);
      }
    }
    return;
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
if (isPreferences && tauri) observePreferencesSize(app, invoke, notify);
render();
if (isPreferences) { await launcher.load().catch(notify); render(); }
if (isPreferences && tauri) {
  await tauri.event.listen('preferences-bookmark', ({ payload }) => {
    pendingBookmark = payload;
    preferenceSection = 'server';
    render();
  });
  await tauri.event.listen('preferences-section', ({ payload }) => {
    if (sectionIds.includes(payload)) { preferenceSection = payload; render(); }
  });
}
if (!isPreferences && !isAiWindow) try {
  if (tauri) {
    const owner = tauri.window.getCurrentWindow().label.replace(/^inspector-/, '');
    await tauri.event.listen('document-change-' + owner, ({payload}) => {
      if (floating || documentState?.inspector !== payload.inspector) { documentState = payload; render(); }
    });
    if (!floating) {
      await tauri.event.listen('remote-bookmarks-changed', () => reloadServerBookmarks().catch(notify));
      await tauri.event.listen('remote-upload-finished', () => { if (serverRoot.open) showRemote().catch(notify); });
      await tauri.event.listen('remote-jobs-changed', remotePanels.update);
      await reloadServerBookmarks().catch(notify);
      await listenForFolderUpdates(owner);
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
