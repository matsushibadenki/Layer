import { applyTypography, sizes, families, fontStatus, fontWeights, effectiveWeight } from './typography.js';
import { toolbarEditor } from './toolbar.js';
import { installFileDrag } from './file-drag.js';
import { installSidebarOrder } from './sidebar-order.js';
import { closeContextMenu, showContextMenu } from './context-menu.js';
import { createFolderTree } from './folder-tree.js';
import { layoutControls, listFields, sizeControls } from './layout.js';
import { createLauncher } from './launcher.js';
import { labels } from './labels.js';
import { icon, folderIcon, colorLabels } from './icons.js';
import { fileArtwork } from './file-artwork.js';
import { aiPanel } from './ai.js';
import { remotePreferences } from './remote.js';
import { remoteWorkspace } from './remote-workspace.js';
import { remoteLibrary } from './remote-library.js';
import { windowBar } from './window-bar.js';
import { viewerGlyphs, viewerIsImage, viewerListing, loadViewerMedia, updateViewerListing } from './viewer.js';
import { createViewerThumbnails, inspectorArtwork, viewerTileArtwork } from './viewer-thumbnails.js';
import { observePreferencesSize } from './preferences-fit.js';
import { createConversion } from './conversion.js';
import {
  configureMotion, effectiveMotionSpeed, motionSpeeds, observeInterfaceMotion, playMotion, trackWorkspaceMotion
} from './motion.js';

const params = new URLSearchParams(location.search);
const isPreferences = params.get('panel') === 'preferences';
const isAiWindow = params.get('panel') === 'ai';
const sectionIds = ['theme', 'language', 'ai', 'server', 'launcher', 'conversion'];
let pendingBookmark = params.has('bookmark') || params.has('session') || params.get('bookmarkEdit') === 'true'
  ? { id: params.get('bookmark'), edit: params.get('bookmarkEdit') === 'true', sessionId: params.get('session') } : undefined;
let preferenceSection = sectionIds.includes(params.get('section')) ? params.get('section') : 'theme';
const floating = params.get('panel') === 'inspector';
const demo = params.has('demo') && !window.__TAURI__;
const tauri = window.__TAURI__;
const fileWindowChrome = Boolean(tauri || (demo && window.opener));
const invoke = tauri?.core.invoke ?? (demo ? (await import('./demo.js')).demoInvoke : async () => { throw 'unsupported'; });
const app = document.querySelector('#app');
const workspaceMotion = trackWorkspaceMotion(app);
const refreshThumbnails = createViewerThumbnails(invoke);
const dialog = document.querySelector('#dialog');
const input = document.querySelector('#dialog-input');
const message = document.querySelector('#status');
const html = document.documentElement;
const motionPreferenceFields = new Set(['animations', 'animationSpeed']);
let preferences = {
  theme: 'system', language: 'system', font: 'system', fontSize: '13', fontWeight: '400',
  alternatingRows: false, animations: true, animationSpeed: 1
};
let sidebarOpen = false;
let serverBookmarks = [];
let sidebarOrder = {};
let collapsedSidebarGroups = new Set();
let bookmarkFileBusy = false;
let remoteInfoVisible = true;
let desktopSidebar = true;
let tabBarVisible = true;
let treeVisible = false;
let submenusHidden = false;
let pathDraft = null;
let menuOpen = false;
let sort = { field: 'name', asc: true };
let query = '';
let documentState;
const doubleClickDelay = 480;
let lastPointer;
let pressedListingBackground = false;
let entryRenameTimer;
let entryRename;
let selectionAnchor;
let selectedPaths = new Set();
let pasting = false;
let noticeTimer;
let lastPreferenceSection;
let lastInspectorSelection;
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
  applyMotionPreferences();
}
function applyMotionPreferences() {
  const enabled = preferences.animations !== false;
  const speed = effectiveMotionSpeed(preferences.animationSpeed);
  configureMotion(enabled, speed);
  const controls = app.querySelector('.motion-settings');
  if (!controls) return;
  controls.querySelector('input').checked = enabled;
  const speedSelect = controls.querySelector('select');
  speedSelect.value = speed;
  speedSelect.disabled = !enabled;
}
function savePreference(field, value) {
  preferences[field] = value;
  try { localStorage.setItem('strata-preferences', JSON.stringify(preferences)); }
  catch { /* The active window can still apply the preference. */ }
  if (motionPreferenceFields.has(field)) applyMotionPreferences();
  else {
    applyPreferences();
    render();
  }
}
loadPreferences();
applyPreferences();

const escape = (value) => String(value ?? '').replace(/[&<>"']/g, (letter) => ({
  '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;'
})[letter]);
const attr = value => escape(value).replace(/\r/g, '&#13;');
const label = (key) => escape(t(key));
const conversion = createConversion({ invoke, t, label, attr, notifyText });
const action = (name, value) => 'data-action="' + attr(name) + '"' + (value === undefined ? '' : ' data-value="' + attr(value) + '"');
function button(text, glyph = text, { name = text, value, pressed, controls, disabled = false, menu = false } = {}) {
  return '<button class="tool" type="button" ' + action(name, value) +
    ' title="' + label(text) + '" aria-label="' + label(text) + '"' +
    (pressed === undefined ? '' : ' aria-pressed="' + pressed + '"') +
    (controls ? ' aria-controls="' + attr(controls) + '"' : '') +
    (menu ? ' aria-haspopup="menu" aria-expanded="false"' : '') +
    (disabled ? ' disabled' : '') + '>' + icon(glyph) + '</button>';
}
function date(value) {
  if (value == null) return '—';
  return new Intl.DateTimeFormat(locale(), { dateStyle: 'medium', timeStyle: 'short' }).format(new Date(value * 1000));
}
const sizeFormatters = new Map();
function size(value) {
  if (value == null) return '—';
  const unit = value >= 1e9 ? 'gigabyte' : value >= 1e6 ? 'megabyte' : value >= 1e3 ? 'kilobyte' : 'byte';
  const divisor = { gigabyte: 1e9, megabyte: 1e6, kilobyte: 1e3, byte: 1 }[unit];
  const language = locale();
  const key = language + ':' + unit;
  if (!sizeFormatters.has(key)) {
    sizeFormatters.set(key, new Intl.NumberFormat(language, { style: 'unit', unit, unitDisplay: 'short', maximumFractionDigits: 1 }));
  }
  return sizeFormatters.get(key).format(value / divisor);
}
function displayMode() { return remoteFiles.active ? remoteFiles.mode : documentState.mode; }
function currentEntries() { return remoteFiles.active ? remoteFiles.entries : documentState.entries; }
function currentPath() { return remoteFiles.active ? remoteFiles.location.path : documentState.path; }
function currentCrumbs() {
  return remoteFiles.active ? remoteFiles.crumbs() : documentState.crumbs.map(([path, name]) => [path, hierarchyName(path, name)]);
}
function parentLocation() {
  const crumbs = remoteFiles.active ? remoteFiles.crumbs() : documentState.crumbs;
  return crumbs.at(-2)?.[0];
}
function currentTitle() {
  return remoteFiles.active ? remoteFiles.crumbs().at(-1)[1] : folderTitle(documentState.path);
}
function visible(entries, search = '') {
  const needle = search.trim().toLocaleLowerCase(locale());
  const collator = new Intl.Collator(locale(), { numeric: true, sensitivity: 'base' });
  const mode = displayMode();
  return entries.filter(item => (remoteFiles.active || documentState.hidden || !item.hidden) && item.name.toLocaleLowerCase(locale()).includes(needle))
    .sort((a, b) => {
      const folders = Number(b.kind === 'folder') - Number(a.kind === 'folder');
      if (folders && mode !== 'list') return folders;
      const value = item => sort.field === 'permissions'
        ? item.permissions?.bits ?? (item.permissions ? Number(item.permissions.readonly) : null)
        : item[sort.field];
      if (sort.field !== 'name' && mode === 'list') {
        const missing = Number(value(a) == null) - Number(value(b) == null);
        if (missing) return missing;
      }
      const sortText = entry => sort.field === 'kind' ? t(entry.kind) :
        sort.field === 'color_label' ? t('label_' + (entry.color_label || 'none')) : entry.name;
      const comparison = ['name', 'kind', 'color_label'].includes(sort.field) ? collator.compare(sortText(a), sortText(b)) :
        sort.field === 'permissions' && remoteFiles.active ? collator.compare(a.permissions || '', b.permissions || '') :
          (value(a) ?? -1) - (value(b) ?? -1);
      return (sort.asc ? 1 : -1) * (comparison || collator.compare(a.name, b.name));
    });
}
function placeTitle(path, fallback) {
  const place = documentState.places.find(item => item.path === path);
  return place ? labels[locale()][place.label] ?? fallback : fallback;
}
function hierarchyName(path, name) {
  if (path === documentState.crumbs[0]?.[0]) {
    return documentState.root_volume_name || (path === '/' ? placeTitle(path, name) : name);
  }
  return placeTitle(path, name);
}
function folderTitle(path) {
  const name = documentState.crumbs.find(([crumb]) => crumb === path)?.[1] ??
    documentState.columns.find(column => column.path === path)?.name ?? path;
  return hierarchyName(path, name);
}
const mediaIcons = {
  local: ['root', 'localMedia', '2 5 20 14'],
  network: ['network', 'networkMedia', '2 2 20 20'],
  removable: ['removableDrive', 'removableMedia', '5 2 14 20'],
  unknown: ['root', 'storageMedia', '2 5 20 14']
};
function directoryHeading() {
  const [glyph, description, viewBox] = remoteFiles.active ? mediaIcons.network : mediaIcons[documentState.media] ?? mediaIcons.unknown;
  const caption = label(description);
  return '<div class="folder-title"><span class="folder-media" role="img" aria-label="' + caption + '" title="' +
    caption + '">' + icon(glyph, viewBox) + '</span><h1><button type="button" class="path-title" data-path-menu="heading"' +
    ' aria-haspopup="menu" aria-expanded="false" title="' + attr(currentPath()) + '">' +
    escape(currentTitle()) + '</button></h1></div>';
}
function orderAttributes(group, id) {
  return tauri ? ' data-order-group="' + group + '" data-order-id="' + attr(id) + '"' : '';
}
function orderedPlaces(group, items) {
  const order = new Map((sidebarOrder[group] || []).map((id, index) => [id, index]));
  return items.sort((a, b) => (order.get(a.label) ?? Infinity) - (order.get(b.label) ?? Infinity));
}
function placeButton(place, group) {
  return '<button class="place"' + orderAttributes(group, place.label) + ' ' + action('navigate', place.path) + (!remoteFiles.active && place.path === documentState.path ? ' aria-current="location"' : '') +
    ' title="' + attr(place.path) + '">' + icon(({ documents: 'file', workspace: 'folder' })[place.label] || place.label) + '<span>' + escape(placeTitle(place.path, folderTitle(place.path))) + '</span></button>';
}
function sidebarGroup(key, text, items, tools = '') {
  const id = 'sidebar-group-' + key;
  const closed = collapsedSidebarGroups.has(key);
  const title = label(text);
  return '<div class="group-title"><h2><button type="button" class="group-toggle" ' +
    action('toggleSidebarGroup', key) + ' aria-controls="' + id + '" aria-expanded="' + !closed + '" title="' + title + '">' +
    '<span>' + title + '</span>' + icon('chevron') + '</button></h2>' + tools + '</div>' +
    '<div id="' + id + '"' + (closed ? ' hidden' : '') + '>' + items + '</div>';
}
function applySidebarGroups(groups) {
  collapsedSidebarGroups = new Set(groups);
  for (const toggle of app.querySelectorAll('.sidebar .group-toggle')) {
    const closed = collapsedSidebarGroups.has(toggle.dataset.value);
    const group = document.getElementById(toggle.getAttribute('aria-controls'));
    if (closed && group.contains(document.activeElement)) toggle.focus({ preventScroll: true });
    const opening = !closed && group.hidden;
    group.hidden = closed;
    if (opening) playMotion(group, 'fromTop');
    toggle.setAttribute('aria-expanded', String(!closed));
  }
}
async function toggleSidebarGroup(key) {
  if (tauri) {
    await invoke('toggle_sidebar_group', { group: key });
  } else {
    const groups = [...collapsedSidebarGroups];
    applySidebarGroups(collapsedSidebarGroups.has(key) ? groups.filter(group => group !== key) : [...groups, key]);
  }
}
function side() {
  const places = documentState.places;
  const isLocation = place => ['root', 'workspace'].includes(place.label);
  const favorites = orderedPlaces('favorites', places.filter(place => !isLocation(place)))
    .map(place => placeButton(place, 'favorites')).join('');
  const locations = orderedPlaces('locations', places.filter(isLocation))
    .map(place => placeButton(place, 'locations')).join('');
  return '<aside class="sidebar" data-desktop="' + desktopSidebar + '" data-open="' + sidebarOpen + '">' +
    '<nav aria-label="' + label('favorites') + '">' +
    sidebarGroup('favorites', 'favorites', favorites) +
    sidebarGroup('locations', 'locations', locations) +
    (tauri ? serverSidebarGroup() : '') +
    '</nav>' + layout.separator('sidebar', label('sidebarWidth')) + '</aside>';
}
function serverSidebarGroup() {
  const tools = '<div class="bookmark-tools">' +
    button('remoteBookmarkImport', 'fileImport', { disabled: bookmarkFileBusy }) +
    button('remoteBookmarkExport', 'fileExport', { disabled: bookmarkFileBusy || !serverBookmarks.length }) + '</div>';
  const bookmarks = serverBookmarks.map(bookmark => '<button class="place"' + orderAttributes('server', bookmark.id) +
    ' ' + action('serverBookmark', bookmark.id) + ' title="' + attr(bookmark.name) + '">' +
    icon('network') + '<span>' + escape(bookmark.name) + '</span></button>').join('');
  const commands =
    '<button class="place" ' + action('remoteBookmarkRegister') + ' title="' + label('remoteBookmarkRegister') + '">' +
    icon('plus') + '<span>' + label('remoteBookmarkRegister') + '</span></button>' +
    '<button class="place" ' + action('remote') + (remoteFiles.active ? ' aria-current="location"' : '') + '>' +
    icon('network') + '<span>' + (remoteFiles.active ? escape(remoteFiles.location.server) : label('server')) + '</span></button>' +
    '<button class="place" ' + action('transferQueue') + '>' + icon('transferQueue') + '<span>' + label('remoteQueue') + '</span></button>';
  return sidebarGroup('server', 'remoteBookmarks', bookmarks + commands, tools);
}
function crumbs() {
  if (pathDraft !== null) return '<nav class="crumbs" aria-label="' + label('location') + '"><form class="address-line"><input id="path-input" aria-label="' + label('editPath') + '" value="' + attr(pathDraft) + '" autocomplete="off" autocapitalize="off" spellcheck="false"></form></nav>';
  const crumbs = remoteFiles.active ? remoteFiles.crumbs() : documentState.crumbs.map(([path, name]) => [path, placeTitle(path, name)]);
  return '<nav class="crumbs" aria-label="' + label('location') + '"' + (submenusHidden ? ' hidden' : '') + '>' + crumbs.map(([path, name], index, paths) =>
    index === paths.length - 1 ? '<button class="crumb-current" ' + action('editPath') + ' aria-current="location" title="' + label('editPath') + '">' + escape(name) + '</button>' :
      '<button ' + action(remoteFiles.active ? 'remoteBrowse' : 'navigate', path) + ' title="' + attr(path) + '">' + escape(name) + '</button>' + icon('chevron')
  ).join('') + '</nav>';
}
function editPath() {
  pathDraft = currentPath();
  app.querySelector('.crumbs').outerHTML = crumbs();
  const field = app.querySelector('#path-input');
  field.focus();
  field.select();
  playMotion(field, 'content');
}
function motionSettings() {
  const enabled = preferences.animations !== false;
  const speed = effectiveMotionSpeed(preferences.animationSpeed);
  const format = new Intl.NumberFormat(locale(), { maximumFractionDigits: 2 });
  return '<div class="motion-settings"><label><span>' + label('animations') +
    '</span><input type="checkbox" data-preference="animations"' + (enabled ? ' checked' : '') + '></label>' +
    '<label><span>' + label('animationSpeed') + '</span><select data-preference="animationSpeed"' +
    (enabled ? '' : ' disabled') + '>' + motionSpeeds.map(rate =>
      '<option value="' + rate + '"' + (rate === speed ? ' selected' : '') + '>' +
      escape(format.format(rate)) + '×</option>').join('') + '</select></label></div>';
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
function desktopBar(title, actions, directoryPath) {
  return windowBar({ title, closeLabel: label('closeWindow'), actions, directoryPath, draggable: Boolean(tauri) });
}
function preferencesView() {
  const sections = [['theme', 'appearance'], ['language', 'language'], ['ai', 'ai'], ['server', 'network'], ['launcher', 'rail'], ['conversion', 'convert']];
  const values = preferenceSection === 'theme'
    ? ['system', 'light', 'dark', 'paper'].map(key => [key, t(key)])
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
    preferenceSection === 'conversion' ? '<div class="conversion-host"></div>' :
    '<fieldset aria-labelledby="preference-heading">' + values.map(([value, name]) =>
      '<label><input type="radio" name="' + preferenceSection + '" data-preference="' + preferenceSection + '" value="' + attr(value) + '"' +
      (preferences[preferenceSection] === value ? ' checked' : '') + '><span>' + escape(name) + '</span></label>').join('') +
    (preferenceSection === 'theme' ? '<label><input type="checkbox" data-preference="alternatingRows"' +
      (preferences.alternatingRows === true ? ' checked' : '') + '><span>' + label('alternatingRows') + '</span></label>' : '') +
    '</fieldset>' + (preferenceSection === 'theme' ? motionSettings() + typographySettings() : '')) + '</main></div>';
}
async function openPreferences(section = null, bookmarkId = null, bookmarkEdit = false) {
  if (tauri) {
    try {
      const sessionId = section === 'server' && remoteFiles.active ? remoteFiles.location.session_id : null;
      await invoke('open_preferences', { language: locale(), section, bookmarkId, bookmarkEdit, sessionId });
    } catch (error) { notify(error); }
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
const aiRoot = document.createElement('section');
aiRoot.id = 'ai-panel';
const serverRoot = document.createElement('section');
serverRoot.id = 'remote-dialog';
const remoteSettings = isPreferences ? remotePreferences(invoke, locale, t, serverRoot) : null;
function fileTab(id, document = null) {
  const tab = { id, document, query: '', sort: {field: 'name', asc: true}, remoteInfo: true };
  tab.remote = remoteWorkspace(invoke, t, moved => {
    if (tab !== activeTab) {
      if (moved) { tab.query = ''; tab.scroll = null; }
      return;
    }
    if (moved) {
      pathDraft = null;
      query = '';
      lastPointer = null;
      menuOpen = false;
      sidebarOpen = false;
      closeContextMenu();
    }
    if (documentState) render(false, !moved);
  }, notify);
  return tab;
}
let activeTab = fileTab('0');
let tabs = [activeTab];
let remoteFiles = activeTab.remote;

function tabCaption(tab) {
  if (tab.remote.active) return tab.remote.crumbs().at(-1)[1];
  const state = tab.document;
  if (!state) return 'Layer';
  const [path, name] = state.crumbs.at(-1) ?? [state.path, state.path];
  const place = state.places.find(place => place.path === path);
  return path === state.crumbs[0]?.[0] && state.root_volume_name ||
    (place ? labels[locale()][place.label] ?? name : name);
}
function showTabArea() {
  return tabBarVisible && (!submenusHidden || tabs.length > 0);
}
function tabBar() {
  if (!tauri) return '';
  const contents = tabs.map(tab => {
    const caption = tabCaption(tab);
    const current = tab === activeTab;
    const hint = tab.remote.active ? tab.remote.location.server + ' · ' + tab.remote.location.path : tab.document?.path ?? caption;
    const server = tab.remote.active && tab.remote.location.path !== '/' ? tab.remote.location.server : '';
    return '<div class="file-tab" role="presentation" data-current="' + current + '">' +
      '<button type="button" class="file-tab-select" role="tab" aria-controls="file-tab-panel" aria-selected="' + current +
      '" tabindex="' + (current ? '0' : '-1') + '" ' + action('selectTab', tab.id) + ' title="' + attr(hint) + '">' +
      icon(tab.remote.active ? 'network' : 'folder') + '<span class="file-tab-caption"><span dir="auto">' + escape(caption) +
      '</span>' + (server ? '<small dir="auto">' + escape(server) + '</small>' : '') + '</span></button>' +
      (tabs.length > 1 ? '<button type="button" class="file-tab-close" ' + action('closeTab', tab.id) +
        ' title="' + label('closeTab') + '" aria-label="' + attr(t('closeTab') + ' · ' + caption) + '">' + icon('close') + '</button>' : '') +
      '</div>';
  }).join('');
  return '<div id="file-tabs" class="file-tabs"' + (showTabArea() ? '' : ' hidden') + '>' +
    '<div class="file-tab-strip" role="tablist" aria-label="' + label('fileTabs') + '">' + contents + '</div>' +
    button('newTab', 'plus') + '</div>';
}
function queueTab(operation) {
  const queued = actionQueue.then(operation).catch(error => { notify(error); return false; });
  actionQueue = queued;
  return queued;
}
function revealActiveTab({ focus = true } = {}) {
  if (!showTabArea()) return;
  const strip = app.querySelector('.file-tab-strip');
  const selected = strip?.querySelector('.file-tab-select[aria-selected=true]');
  if (!selected) return;
  if (strip.scrollWidth > strip.clientWidth) {
    const tab = selected.closest('.file-tab').getBoundingClientRect();
    const viewport = strip.getBoundingClientRect();
    if (tab.left < viewport.left) strip.scrollLeft += Math.floor(tab.left - viewport.left);
    else if (tab.right > viewport.right) strip.scrollLeft += Math.ceil(tab.right - viewport.right);
  }
  if (focus) selected.focus({ preventScroll: true });
}
function toggleTree() {
  return queueTab(async () => {
    treeVisible = demo ? !treeVisible : await invoke('folder_tree_visibility', { toggle: true });
    const toggle = app.querySelector('[data-action=folderTree]');
    toggle?.setAttribute('aria-pressed', String(treeVisible));
    if (treeVisible) {
      updateFolderTree();
      toggle?.setAttribute('aria-controls', 'folder-tree');
    } else {
      folderTree.close();
      toggle?.removeAttribute('aria-controls');
    }
    layout.observe();
    updateWorkspaceMotion();
  });
}
function toggleTabBar() {
  return queueTab(async () => {
    tabBarVisible = await invoke('file_tab_bar_visibility', { toggle: true });
    app.querySelector('#file-tabs').hidden = !showTabArea();
    app.querySelector('[data-action=toggleTabs]')?.setAttribute('aria-pressed', String(showTabArea()));
    if (showTabArea()) revealActiveTab({ focus: false });
    updateWorkspaceMotion();
  });
}
function toggleSubmenus() {
  return queueTab(async () => {
    submenusHidden = demo ? !submenusHidden : await invoke('file_submenus_visibility', { toggle: true });
    if (submenusHidden) {
      pathDraft = null;
      launcher.dismiss();
      folderTree.close();
    }
    render();
    app.querySelector('[data-action=toggleSubmenus]')?.focus({ preventScroll: true });
  });
}
async function activateTab(tab) {
  if (tab === activeTab) { revealActiveTab(); return; }
  const previous = activeTab;
  const snapshot = await invoke('activate_file_tab', { id: tab.id });
  Object.assign(previous, { document: documentState, query, sort, scroll: listingScroll(app.querySelector('.entries')),
    anchor: selectionAnchor, remoteInfo: remoteInfoVisible });
  if (entryRename) closeEntryRename();
  clearTimeout(entryRenameTimer);
  closeContextMenu();
  activeTab = tab;
  remoteFiles = tab.remote;
  documentState = tab.document = snapshot;
  query = tab.query;
  sort = tab.sort;
  selectionAnchor = tab.anchor;
  remoteInfoVisible = tab.remoteInfo;
  pathDraft = null;
  lastPointer = null;
  menuOpen = false;
  sidebarOpen = false;
  render(false, false, false);
  restoreListingScroll(app.querySelector('.entries'), tab.scroll);
  revealActiveTab();
  if (tab.remoteDirty) {
    tab.remoteDirty = false;
    tab.remote.refresh();
  }
}
async function addFileTab({ path, listing, mode } = {}) {
  const result = await invoke('new_file_tab', { path });
  const tab = fileTab(result.id, result.document);
  if (listing) tab.remote.enter(listing, mode);
  tabs.push(tab);
  await activateTab(tab);
}
function newTab(options = {}) {
  return queueTab(() => addFileTab(options));
}
function selectTab(id) {
  return queueTab(async () => {
    const tab = tabs.find(item => item.id === id);
    if (tab) await activateTab(tab);
  });
}
async function removeTab(tab) {
  await invoke('close_file_tab', { id: tab.id });
  tab.remote.clear();
  tabs = tabs.filter(item => item !== tab);
}
function closeTab(id) {
  return queueTab(async () => {
    if (tabs.length < 2) return;
    const index = tabs.findIndex(tab => tab.id === id);
    if (index < 0) return;
    const tab = tabs[index];
    if (tab === activeTab) await activateTab(tabs[index + 1] ?? tabs[index - 1]);
    await removeTab(tab);
    render();
    revealActiveTab();
  });
}
function duplicateTab() {
  return newTab({ listing: remoteFiles.location, mode: displayMode() });
}
function openRemoteFolderTab(item) {
  const path = remoteFiles.folderPath(item);
  const sessionId = remoteFiles.location.session_id;
  const mode = remoteFiles.mode;
  if (path) queueTab(async () => {
    const listing = await invoke('browse_remote', { path, sessionId });
    await addFileTab({listing, mode});
  });
}
function sessionEnded(sessionId) {
  return queueTab(async () => {
    const closed = tabs.filter(tab => tab.remote.location?.session_id === sessionId);
    if (!closed.length) return;
    const next = tabs.find(tab => !closed.includes(tab));
    if (closed.includes(activeTab)) {
      if (next) await activateTab(next);
      else {
        activeTab.remote.clear();
        query = '';
        pathDraft = null;
        selectionAnchor = undefined;
        menuOpen = false;
        closeContextMenu();
      }
    }
    for (const tab of closed) {
      if (tab !== activeTab) await removeTab(tab);
    }
    render(false, false);
    revealActiveTab();
  });
}
const remotePanels = remoteLibrary(invoke, t, notify);
async function reloadServerBookmarks() {
  serverBookmarks = await invoke('remote_bookmarks');
  if (documentState) render();
}
async function bookmarkFile(importing) {
  if (bookmarkFileBusy) return;
  const controls = () => app.querySelectorAll('.bookmark-tools button');
  bookmarkFileBusy = true;
  for (const button of controls()) button.disabled = true;
  try {
    const result = await invoke(importing ? 'remote_bookmark_import' : 'remote_bookmark_export');
    if (importing && typeof result === 'number') {
      notify(t('remoteBookmarksImported').replace('{n}', new Intl.NumberFormat(locale()).format(result)));
    } else if (result) notify('remoteBookmarksExported');
  } finally {
    bookmarkFileBusy = false;
    for (const button of controls()) button.disabled = button.dataset.action === 'remoteBookmarkExport' && !serverBookmarks.length;
  }
}
async function showServer() {
  if (remoteFiles.active) return;
  const listing = tauri ? await invoke('remote_status') : null;
  if (listing) revealServer(listing);
  else await openPreferences('server');
}
function revealServer(listing) {
  return queueTab(async () => {
    const tab = tabs.find(tab => tab.remote.location?.session_id === listing.session_id && tab.remote.location.path === listing.path);
    if (tab) await activateTab(tab);
    else await addFileTab({ listing, mode: documentState ? displayMode() : 'list' });
  });
}
async function openServerBookmark(id) {
  const listing = await invoke('remote_use_bookmark', { id });
  if (listing) await revealServer(listing);
  else await openPreferences('server', id);
}
function openLocal(path) {
  if (!remoteFiles.active) return send('navigate', path);
  return queueTab(async () => {
    const tab = tabs.find(tab => !tab.remote.active && tab.document?.path === path);
    if (tab) await activateTab(tab);
    else await addFileTab({path});
  });
}
function stepLocation(forward) {
  if (remoteFiles.active) remoteFiles.step(forward);
  else send(forward ? 'forward' : 'back');
}
function goToParent() {
  const parent = parentLocation();
  if (parent === undefined) return;
  if (remoteFiles.active) browseServer(parent);
  else send('navigate', parent);
}
async function browseServer(path) {
  const wasEditing = pathDraft !== null;
  try {
    if (await remoteFiles.browse(path) && wasEditing) {
      message.hidden = true;
      if (pathDraft !== null) {
        pathDraft = null;
        app.querySelector('.crumbs').outerHTML = crumbs();
      }
      app.querySelector('.crumb-current')?.focus({ preventScroll: true });
    }
  } catch (error) {
    if (pathDraft !== null) {
      const field = app.querySelector('#path-input');
      field?.setAttribute('aria-invalid', 'true');
      field?.focus();
    }
    notify(error);
  }
}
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
const folderTree = createFolderTree({
  label, attr, separator: layout.separator,
  navigate: path => remoteFiles.active ? browseServer(path) : openLocal(path)
});
function updateFolderTree(focus = false) {
  if (!treeVisible || submenusHidden) return;
  const remote = remoteFiles.active ? remoteFiles : null;
  folderTree.update(app.querySelector('.file-browser'), activeTab, {
    source: remote?.location.session_id ?? 'local',
    crumbs: currentCrumbs(),
    children: remote ? remote.treeChildren() : documentState.entries.filter(item => item.kind === 'folder'),
    title: remote ? (_, name) => name : hierarchyName,
    glyph: remote ? 'network' : 'root',
    hidden: Boolean(remote) || documentState.hidden,
    language: locale(),
    text: t,
    load: remote ? remote.treeFolders : path => invoke('list_tree_folders', { path })
  }, focus);
}
const launcher = createLauncher({ invoke, demo, label, attr, render, navigate: openLocal });
const barEditor = toolbarEditor({ invoke, demo, label, render, notify });
function toolbar() {
  const buttonSpace = '<span class="tool toolbar-button-space" aria-hidden="true"></span>';
  const panelToggle = button('toggleSubmenus', 'submenus', { pressed: submenusHidden });
  const controls = {
    launcher: '<span class="toolbar-pair">' + panelToggle + button('launcher', 'rail', {
      name: 'toggleRail', pressed: !submenusHidden && launcher.visible(), disabled: submenusHidden
    }) + '</span>',
    favorites: button('favorites', 'sidebar', { name: 'sidebar', disabled: submenusHidden,
      pressed: !submenusHidden && (matchMedia('(min-width:761px)').matches ? desktopSidebar : sidebarOpen) }),
    back: '<span class="toolbar-pair">' + buttonSpace +
      button('parentFolder', 'parentFolder', { disabled: parentLocation() === undefined }) +
      button('back', 'back', { disabled: !(remoteFiles.active ? remoteFiles.canBack : documentState.back) }) + '</span>',
    forward: '<span class="toolbar-pair">' +
      button('forward', 'forward', { disabled: !(remoteFiles.active ? remoteFiles.canForward : documentState.forward) }) +
      buttonSpace + '</span>',
    inspector: button('inspector', 'inspector', { disabled: submenusHidden,
      pressed: !submenusHidden && (remoteFiles.active ? remoteInfoVisible : documentState.inspector !== 'closed') }),
    server: button('server', 'network', { name: remoteFiles.active ? 'remoteServerSettings' : 'remote' }), ai: button('ai'), settings: button('settings'), newWindow: button('newWindow'),
    toggleTabs: button('toggleTabs', 'toggleTabs', { pressed: showTabArea(), controls: 'file-tabs' }),
    folderTree: button('folderTree', 'folderTree', { disabled: submenusHidden,
      pressed: !submenusHidden && treeVisible, controls: !submenusHidden && treeVisible ? 'folder-tree' : undefined }),
    flex: '<span class="toolbar-flex"></span>', space: '<span class="toolbar-space"></span>',
    search: '<label class="search">' + icon('search') + '<input id="search" type="search" spellcheck="false" autocomplete="off" aria-label="' +
      label('search') + '" placeholder="' + label('search') + '" value="' + attr(query) + '"></label>'
  };
  for (const mode of ['grid','list','columns','viewer','viewerGrid']) {
    controls[mode] = button(mode, mode, { name: 'mode', value: mode, pressed: displayMode() === mode,
      disabled: remoteFiles.active && !['grid', 'list'].includes(mode) });
  }
  const pairs = { viewerGrid: 'folderTree', newWindow: 'toggleTabs' };
  const keys = barEditor.keys();
  const tools = keys.flatMap((key, index) => {
    if (pairs[keys[index - 1]] === key) return [];
    const next = pairs[key];
    return next && keys[index + 1] === next
      ? ['<span class="toolbar-pair">' + controls[key] + controls[next] + '</span>']
      : [controls[key]];
  });
  if (!keys.includes('launcher')) tools.unshift(panelToggle);
  return '<header class="toolbar"' + (tauri ? ' data-tauri-drag-region="deep"' : '') + '>' + tools.join('') + '</header>';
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
function openPathMenu(event) {
  const anchor = event.target.closest('[data-path-menu]');
  if (!anchor) return false;
  const remote = remoteFiles.active;
  const origin = currentPath();
  const items = currentCrumbs().map(([path, name], index) => {
    const current = path === origin;
    const glyph = index > 0 ? 'folder' : remote ? 'network' : path === '/' && !current ? 'root' :
      (mediaIcons[documentState.media] ?? mediaIcons.unknown)[0];
    return { title: name, glyph, current, run: () => {
      if (current || remoteFiles.active !== remote || currentPath() !== origin) return;
      return remote ? browseServer(path) : send('navigate', path);
    } };
  }).reverse();
  showContextMenu(event, items, t('location'), anchor, notify);
  return true;
}
function conversionChoices(item, check) {
  const presets = conversion.presets(item.conversion_kind);
  return [
    ...presets.map(preset => ({
      title: preset.name,
      run: async () => {
        await check();
        return conversion.convert(item.path, preset.id);
      }
    })),
    ...(presets.length ? [null] : []),
    { title: t('conversionManagePresets'), run: () => openPreferences('conversion') }
  ];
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
  if (row.dataset.action === 'remoteEntry') {
    const item = remoteFiles.getEntry(path);
    if (!item) return false;
    remoteFiles.select(path);
    syncSelection(visible(currentEntries(), query));
    const choices = [
      { title: t(item.kind === 'file' && remoteFiles.location.google_path ? 'googleOpen' : 'open'),
        glyph: 'open', disabled: !remoteFiles.canOpen(item), run: () => remoteFiles.open(item) },
      ...(remoteFiles.folderPath(item) ? [{ title: t('openInTab'), run: () => openRemoteFolderTab(item) }] : []),
      { title: t(item.kind === 'folder' ? 'remoteDownloadFolder' : 'remoteDownload'),
        glyph: 'downloads', disabled: !remoteFiles.canDownload(item), run: () => remoteFiles.download(item) }
    ];
    showContextMenu(event, choices, item.name, row, notify);
    return true;
  }
  const directory = row.closest('[data-folder]')?.dataset.folder ?? documentState.path;
  const entries = directory === documentState.path ? documentState.entries : documentState.columns.find(c => c.path === directory)?.entries;
  const item = entries?.find(entry => entry.path === path);
  if (!item) return false;
  const paths = directory === documentState.path && selectedPaths.has(path) ? [...selectedPaths] : [path];
  const single = paths.length === 1;
  if (directory !== documentState.path) send('navigate', directory);
  if (directory !== documentState.path || !selectedPaths.has(path)) send('select', path);
  const run = (command, value) => send(command, value, paths);
  const checkFolder = async () => {
    await actionQueue;
    if (documentState.path !== directory || !paths.every(p => documentState.entries.some(entry => entry.path === p))) throw 'missing';
  };
  const choice = (key, execute, enabled = true) => ({
    title: t(key), glyph: ['trash', 'share', 'tags'].includes(key) ? key : null, disabled: !enabled,
    run: async () => {
      await checkFolder();
      return execute();
    }
  });
  const count = single ? item.name : t('count').replace('{n}', paths.length);
  const colors = new Set(entries.filter(entry => paths.includes(entry.path)).map(entry => entry.color_label));
  const setColor = color => send('setLabel', JSON.stringify({ paths, color }));
  const conversions = single && tauri && item.conversion_kind ? conversionChoices(item, checkFolder) : null;
  const items = [
    choice('open', () => run('open', path), single && (!demo || item.kind === 'folder')),
    ...(tauri && single && item.kind === 'folder' ? [choice('openInTab', () => newTab({path}))] : []),
    {title: t('openWith'), disabled: demo || !single || item.kind !== 'file', children: [
      choice('defaultApp', () => run('open', path)), choice('chooseApp', () => invoke('open_with', {path}))
    ]},
    choice('reveal', () => run('reveal'), single && !demo), null,
    choice('trash', () => promptFor('trash', paths), documentState.trash && !demo), null,
    choice('getInfo', () => documentState.inspector === 'floating' ? run('float') : run('dock'), single && !submenusHidden),
    choice('editPermissions', () => editPermissions(documentState.entries.find(entry => entry.path === path)), single && !demo && Boolean(item.permissions)),
    choice('rename', () => promptFor('rename', paths), single && !demo),
    {...choice('compress', () => run('archive'), !demo), title: t('compress').replace('{name}', () => count)},
    choice('duplicate', () => run('duplicate'), !demo),
    choice('alias', () => run('alias'), !demo),
    choice('quickLook', () => ['vector', 'project', 'pdf'].includes(item.viewer_kind) ? send('mode', 'viewer', [path]) :
      mac && !demo ? run('quickLook') : previewItem(item), single),
    ...(conversions ? [{ title: t('convertMedia'), glyph: 'convert', children: conversions }] : []),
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
function sidebarRow(group, id) {
  return [...app.querySelectorAll('.sidebar [data-order-group]')].find(row =>
    row.dataset.orderGroup === group && row.dataset.orderId === id);
}
async function moveSidebarItem(group, source, target, after) {
  if (group === 'server') await invoke('remote_bookmark_move', { source, target, after });
  else await invoke('move_sidebar_place', { group, source, target, after });
  sidebarRow(group, source)?.focus({ preventScroll: true });
}
function bookmarkContext(event) {
  const button = event.target.closest('.sidebar [data-order-group]');
  if (!button) return false;
  const { orderGroup: group, orderId: id } = button.dataset;
  const rows = [...app.querySelectorAll('.sidebar [data-order-group="' + group + '"]')];
  const index = rows.indexOf(button);
  const move = (after, neighbor) => ({
    title: t(after ? 'sidebarMoveDown' : 'sidebarMoveUp'),
    disabled: !neighbor, run: () => moveSidebarItem(group, id, neighbor.dataset.orderId, after)
  });
  const choices = [move(false, rows[index - 1]), move(true, rows[index + 1])];
  const bookmark = group === 'server' && serverBookmarks.find(item => item.id === id);
  if (bookmark) choices.unshift(
    { title: t('remoteBookmarkEdit'), run: () => openPreferences('server', id, true) },
    { title: t('remoteBookmarkRemove'), run: () => remotePanels.removeBookmark(bookmark) }, null
  );
  showContextMenu(event, choices, button.textContent, button, notify);
  return true;
}
app.addEventListener('contextmenu', event => {
  if (!openPathMenu(event) && !bookmarkContext(event) && !openContext(event) && event.target.closest('.toolbar')) { event.preventDefault(); barEditor.open(); }
});
app.addEventListener('click', event => {
  if (event.ctrlKey && event.button === 0 && (mac || event.target.closest('.list-head')) &&
      (openPathMenu(event) || bookmarkContext(event) || openContext(event))) {
    event.stopImmediatePropagation();
  }
}, true);
app.addEventListener('keydown', event => {
  if ((event.key === 'ContextMenu' || (event.key === 'F10' && event.shiftKey)) &&
      (openPathMenu(event) || bookmarkContext(event) || openContext(event))) event.stopPropagation();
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
function filenameSuffix(name) {
  return name.match(/(?:\.tar\.(?:gz|bz2|xz|zst)|\.[a-z0-9]{1,5})$/i);
}
function row(item, view = 'list', behavior = 'select', current = false) {
  const active = behavior === 'remoteEntry' ? remoteFiles.selected?.path === item.path : current || selectedPaths.has(item.path);
  const iconTile = view === 'tile';
  const viewerTile = view === 'viewer-tile';
  const canRename = !demo && behavior === 'select' && ['tile', 'list', 'compact'].includes(view);
  const renameClass = canRename ? ' entry-filename' : '';
  const glyph = viewerTile && viewerGlyphs[item.viewer_kind];
  const artwork = iconTile && item.kind === 'file' ? fileArtwork(item) : glyph ? icon(glyph) : entryIcon(item, iconTile || viewerTile);
  const tileArt = iconTile && behavior === 'select' && tauri && item.kind === 'file'
    ? viewerTileArtwork(item, artwork, attr, 'icons') : artwork;
  const suffix = iconTile && item.kind === 'file' ? filenameSuffix(item.name) : null;
  const filename = suffix?.index > 0 ? escape(item.name.slice(0, suffix.index)) +
    '<wbr><span class="tile-suffix">' + escape(suffix[0]) + '</span>' : escape(item.name);
  const caption = (colorLabels.includes(item.color_label) ? '<i class="label-dot" data-color="' + item.color_label +
    '" aria-label="' + label('label_' + item.color_label) + '"></i>' : '') + filename;
  const fileSize = iconTile && item.bytes != null ? size(item.bytes) : '';
  const name = '<span class="item-name">' + (iconTile
    ? '<span class="tile-art" aria-hidden="true">' + tileArt + '</span><span class="tile-caption"><span class="tile-name' + renameClass + '"><span class="tile-label">' +
      caption + '</span></span>' + (fileSize ? '<small class="tile-size">' + escape(fileSize) + '</small>' : '') + '</span>'
    : (viewerTile ? viewerTileArtwork(item, artwork, attr) : artwork) + (canRename ? '<span class="entry-filename">' : '<span>') + caption + '</span>') + '</span>';
  const cells = view !== 'list' ? name : layout.fields().map(field => {
    if (field === 'name') return name;
    const text = field === 'permissions' ? (behavior === 'remoteEntry' ? item.permissions || '—' : permissionsText(item.permissions)) :
      field === 'modified' ? date(item.modified) : field === 'size' ? size(item.bytes) :
      field === 'kind' ? t(item.kind) : item.color_label ? t('label_' + item.color_label) : '—';
    return '<span class="' + field + '">' + escape(text) + '</span>';
  }).join('');
  return '<button class="entry ' + view + '" ' + action(behavior, item.path) + (behavior === 'select' && !demo ? ' draggable="true" data-entry-kind="' + attr(item.kind) + '"' : '') +
    ' aria-pressed="' + active + '" aria-label="' + attr(item.name) + '"' +
    (fileSize ? ' aria-description="' + attr(t('size') + ' ' + fileSize) + '"' : '') + ' title="' + attr(item.name + (item.color_label ? ' · ' + t('label_' + item.color_label) : '')) + '">' + cells + '</button>';
}
function listing(items) {
  const mode = displayMode();
  const entryAction = remoteFiles.active ? 'remoteEntry' : 'select';
  if (mode === 'viewerGrid') {
    return '<div class="entries viewer-grid" role="group" aria-label="' + label('viewerGrid') + '">' +
      (items.map(item => row(item, 'viewer-tile')).join('') || '<p class="empty">' + label('empty') + '</p>') + '</div>';
  }
  if (mode === 'viewer') {
    return viewerListing(items, documentState, { escape, attr, label, button, row, date, size });
  }
  if (mode === 'columns') {
    const parent = documentState.columns.find(column => column.path !== documentState.selected?.path);
    const child = documentState.columns.find(column => column.path === documentState.selected?.path);
    const column = (path, content) => '<section class="column" data-folder="' + attr(path) + '"><h2 title="' + attr(path) + '">' + escape(folderTitle(path)) + '</h2><div class="column-body">' +
      (content || '<p class="empty">' + label('empty') + '</p>') + '</div>' + layout.separator('column', label('columnWidth') + ' · ' + attr(folderTitle(path))) + '</section>';
    return '<div class="entries columns">' + (parent ? column(parent.path, visible(parent.entries).filter(item => item.kind === 'folder')
      .map(item => row(item, 'compact', 'navigate', item.path === documentState.path)).join('')) : '') +
      column(documentState.path, items.map(item => row(item, 'compact')).join('')) +
      (child ? column(child.path, visible(child.entries).map(item => row(item, 'compact', item.kind === 'folder' ? 'navigate' : 'child')).join('')) : columnPreview(items)) + '</div>';
  }
  if (mode === 'grid') {
    return '<div class="entries grid-items">' + (items.map(item => row(item, 'tile', entryAction)).join('') || '<p class="empty">' + label('empty') + '</p>') + '</div>';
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
    (items.map(item => row(item, 'list', entryAction)).join('') || '<p class="empty">' + label('empty') + '</p>') + '</div></div></div>';
}
function filePreview(item, source) {
  const fields = [['kind', t(item.kind)], ['location', currentTitle()],
    ['modified', date(item.modified)], ['size', size(item.bytes)]];
  if (item.color_label) fields.push(['colorLabel', t('label_' + item.color_label)]);
  const hasArtwork = source !== 'remote' && !demo &&
    (viewerIsImage(item.viewer_kind) || (source === 'column' && item.viewer_kind === 'video'));
  const glyph = '<span class="large-icon">' + entryIcon(item) + '</span>';
  const artwork = hasArtwork ? inspectorArtwork(item, glyph, attr, source) : glyph;
  const text = hasArtwork || source === 'remote' ? null : documentState.preview;
  const textPreview = text == null ? '' : '<section class="text-preview"><h2>' + label('preview') +
    '</h2><pre>' + escape(text) + '</pre></section>';
  const details = '<dl class="preview-fields">' + fields.map(([key, value]) =>
    '<dt>' + label(key) + '</dt><dd>' + escape(value) + '</dd>').join('') + '</dl>';
  return '<div class="item-preview">' + artwork + '<h3 dir="auto">' + escape(item.name) + '</h3></div>' +
    (source === 'column' ? textPreview + details : details + textPreview);
}
function columnPreview(items) {
  if (documentState.selection.length !== 1) return '';
  const item = documentState.selected;
  if (item?.kind !== 'file' || !items.some(entry => entry.path === item.path)) return '';
  return '<section class="column column-preview" aria-label="' + label('filePreview') + '" data-preview-path="' +
    attr(item.path) + '"><div class="column-body">' + filePreview(item, 'column') + '</div></section>';
}
function inspectedMedia() {
  if (!tauri || (!floating && remoteFiles.active)) return null;
  const item = documentState?.selected;
  return item?.conversion_kind ? item : null;
}
function inspectorConversionButton() {
  return inspectedMedia() ? button('convertMedia', 'convert', { name: 'inspectorConvert', menu: true }) : '';
}
function showInspectorConversion(event, target) {
  const item = inspectedMedia();
  if (!item) return;
  const tab = activeTab.id;
  const choices = conversionChoices(item, async () => {
    await actionQueue;
    if (activeTab.id !== tab || inspectedMedia()?.path !== item.path) throw 'missing';
  });
  showContextMenu(event, choices, t('convertMedia'), target, notify);
}
function inspector() {
  const remote = !floating && remoteFiles.active;
  const item = remote ? remoteFiles.selected : documentState.selected;
  const controls = inspectorConversionButton() + (demo || remote ? '' : button('float')) +
    button('close', 'close', { name: 'inspector' });
  return '<aside class="inspector">' + (floating ? '' : layout.separator('inspector', label('inspectorWidth'))) +
    '<div class="inspector-body">' + (floating ? '' : '<div class="panel-bar"><h2>' + label('inspector') + '</h2>' + controls + '</div>') +
    (item ? filePreview(item, remote ? 'remote' : 'inspector') :
      '<div class="panel-empty">' + icon('inspector') + '<p>' + (!remote && selectedPaths.size > 1 ? selectionCount() : label('noSelection')) + '</p></div>') + '</div></aside>';
}
function syncSelection(items) {
  if (displayMode() === 'viewer') updateListing(items);
  for (const entry of app.querySelectorAll('.entry[data-action=select], .entry[data-action=remoteEntry]')) {
    const selected = remoteFiles.active ? remoteFiles.selected?.path === entry.dataset.value : selectedPaths.has(entry.dataset.value);
    entry.setAttribute('aria-pressed', String(selected));
  }
  const panel = app.querySelector('.inspector');
  if (panel) {
    panel.outerHTML = inspector();
    refreshThumbnails(app);
  }
  updateInspectorMotion();
  updateStatus(items);
  const tools = app.querySelector('.file-actions');
  if (tools) tools.innerHTML = fileActions();
}
function selectionCount() {
  const count = remoteFiles.active ? Number(Boolean(remoteFiles.selected)) : selectedPaths.size;
  return count ? t('selected').replace('{n}', new Intl.NumberFormat(locale()).format(count)) : '';
}
function itemCount(items) {
  return t('count').replace('{n}', new Intl.NumberFormat(locale()).format(items.length));
}
function updateStatus(items) {
  app.querySelector('.status-selection').textContent = selectionCount();
  app.querySelector('.status-count').textContent = itemCount(items);
}
function status(items) {
  const control = sizeControls[displayMode()];
  const slider = control ? '<input id="' + control.id + '" type="range" min="' + control.min + '" max="' + control.max +
    '" step="1" value="' + layout.size(control.field) + '" title="' + label(control.field) +
    '" aria-label="' + label(control.field) + '">' : '';
  return '<span class="status-selection">' + escape(selectionCount()) +
    '</span><span class="status-end"><span class="status-count">' + escape(itemCount(items)) + '</span>' + slider + '</span>';
}
function fileActions() {
  if (remoteFiles.active) {
    const item = remoteFiles.selected;
    const choices = [
      ...(remoteFiles.location.can_upload ? ['remoteUpload', 'remoteUploadFolder'] : []),
      'remoteBookmarkAdd', 'remoteQueue', 'remoteServerSettings', 'remoteDisconnect'
    ];
    return button('open', 'open', { name: 'remoteOpen', disabled: !remoteFiles.canOpen(item) }) +
      button('refresh', 'refresh', { name: 'remoteRefresh' }) +
      button(item?.kind === 'folder' ? 'remoteDownloadFolder' : 'remoteDownload', 'downloads', { name: 'remoteDownload', disabled: !remoteFiles.canDownload(item) }) +
      '<div class="settings-wrap">' + button('actions', 'more', { pressed: menuOpen }) + (menuOpen ?
        '<section class="settings" aria-label="' + label('actions') + '">' + choices.map(name =>
          '<button type="button" class="settings-action" ' + action(name) + '>' + label(name) + '</button>').join('') +
        '</section>' : '') + '</div>';
  }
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
      [column.dataset.folder ?? column.dataset.previewPath, column.querySelector('.column-body').scrollTop]))
  };
}
function restoreListingScroll(list, position) {
  if (!list || !position) return;
  list.scrollLeft = position.left;
  const vertical = list.querySelector('.list-body') || list;
  vertical.scrollTop = position.top;
  for (const column of list.querySelectorAll('.column')) {
    column.querySelector('.column-body').scrollTop = position.columns.get(column.dataset.folder ?? column.dataset.previewPath) ?? 0;
  }
}
function updateWorkspaceMotion() {
  workspaceMotion(JSON.stringify([activeTab.id, remoteFiles.location?.session_id, currentPath(), displayMode()]));
}
function updateInspectorMotion() {
  const panel = app.querySelector('.inspector');
  const item = !floating && remoteFiles.active ? remoteFiles.selected : documentState.selected;
  const key = panel && JSON.stringify([activeTab.id, item?.path]);
  if (key !== lastInspectorSelection) {
    playMotion(panel?.querySelector('.item-preview'), 'content');
    lastInspectorSelection = key;
  }
}
function render(selectionOnly = false, preserveScroll = true, preserveFocus = true) {
  if (isAiWindow) {
    if (!aiRoot.isConnected) {
      app.replaceChildren(aiRoot);
      playMotion(aiRoot, 'window');
    }
    showAi().catch(notify);
    return;
  }
  if (isPreferences) {
    for (const field of app.querySelectorAll('input[type=password]')) field.value = '';
    app.innerHTML = preferencesView();
    if (lastPreferenceSection !== preferenceSection) {
      playMotion(app.querySelector('.preferences-pane'), 'view');
      lastPreferenceSection = preferenceSection;
    }
    fontFeedback();
    const convertHost = app.querySelector('.conversion-host');
    if (convertHost) {
      convertHost.append(conversion.root);
      conversion.show();
    }
    const host = app.querySelector('.connection-editor');
    if (host) {
      const ai = preferenceSection === 'ai';
      host.append(ai ? aiRoot : serverRoot);
      const request = ai ? undefined : pendingBookmark;
      if (!ai) pendingBookmark = undefined;
      if (!ai && tauri) remoteSettings.refreshBookmarks().catch(notify);
      (ai ? showAi() : remoteSettings.show(request)).catch(notify);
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
    app.innerHTML = desktopBar(label('inspector'), inspectorConversionButton() + button('dock')) + inspector();
    refreshThumbnails(app);
    updateInspectorMotion();
    return;
  }
  const items = visible(currentEntries(), query);
  if (selectionOnly && !remoteFiles.active && documentState.mode !== 'columns' && app.querySelector('.entries')) {
    syncSelection(items);
    layout.observe();
    return;
  }
  const active = preserveFocus ? document.activeElement : null;
  const tabScroll = app.querySelector('.file-tab-strip')?.scrollLeft;
  const title = active?.dataset.pathMenu;
  const focused = title ? '[data-path-menu="' + title + '"]' :
    ['search','path-input'].includes(active?.id) ? '#' + active.id : null;
  if (app.querySelector('[data-path-menu][aria-expanded=true]')) closeContextMenu();
  const caret = active?.id === 'path-input' ? [active.selectionStart, active.selectionEnd] : null;
  const previousListing = app.querySelector('.entries');
  const scroll = preserveScroll ? listingScroll(previousListing) : null;
  const previousPreview = previousListing?.querySelector('.column-preview')?.dataset.previewPath;
  const viewerClass = { viewer: 'viewer', viewerGrid: 'viewer-grid' }[displayMode()];
  const revealTile = viewerClass && (!preserveScroll || !previousListing?.classList.contains(viewerClass));
  const controls = '<div class="file-actions">' + fileActions() + '</div>';
  const titlebar = fileWindowChrome ? desktopBar(escape(currentTitle()), undefined, attr(currentPath())) : '';
  app.innerHTML = titlebar + '<div class="file-window">' +
    (submenusHidden ? '' : launcher.bar(remoteFiles.active ? null : documentState.path)) +
    '<div class="file-content">' + toolbar() + tabBar() + '<div class="workspace">' + (submenusHidden ? '' : side()) +
    '<main id="file-tab-panel"><div class="file-browser"><div class="file-detail"><div class="folder-heading">' +
    directoryHeading() + controls + '</div>' + listing(items) + '</div></div></main>' +
    (!submenusHidden && (remoteFiles.active ? remoteInfoVisible : documentState.inspector === 'docked') ? inspector() : '') +
    '</div>' + crumbs() + '<footer class="status">' + status(items) + '</footer></div></div>';
  const strip = app.querySelector('.file-tab-strip');
  if (strip && tabScroll !== undefined) strip.scrollLeft = tabScroll;
  if (active?.matches('.file-tab-select')) app.querySelector('.file-tab-select[aria-selected=true]')?.focus({ preventScroll: true });
  updateFolderTree(Boolean(active?.matches('.tree-row')));
  layout.observe();
  loadViewerMedia(app.querySelector('.viewer'), invoke);
  refreshThumbnails(app);
  const crumbBar = app.querySelector('.crumbs');
  if (crumbBar) crumbBar.scrollLeft = crumbBar.scrollWidth;
  const list = app.querySelector('.entries');
  restoreListingScroll(list, scroll);
  const preview = list.querySelector('.column-preview');
  if (preview && (!preserveScroll || preview.dataset.previewPath !== previousPreview)) {
    const viewport = list.getBoundingClientRect();
    const pane = preview.getBoundingClientRect();
    if (pane.left < viewport.left || pane.width > list.clientWidth) list.scrollLeft += pane.left - viewport.left;
    else if (pane.right > viewport.left + list.clientWidth) list.scrollLeft += pane.right - viewport.left - list.clientWidth;
    playMotion(preview, 'content');
  }
  if (revealTile) app.querySelector('.viewer-tile[aria-pressed=true]')?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
  if (focused) app.querySelector(focused)?.focus();
  if (active?.dataset.orderGroup) sidebarRow(active.dataset.orderGroup, active.dataset.orderId)?.focus({ preventScroll: true });
  if (active?.matches('.group-toggle')) {
    app.querySelector('.group-toggle[data-value="' + active.dataset.value + '"]')?.focus({ preventScroll: true });
  }
  if (caret) app.querySelector(focused)?.setSelectionRange(...caret);
  if (active?.classList.contains('entry')) {
    [...app.querySelectorAll('.entry')].find(element =>
      element.dataset.value === active.dataset.value && element.dataset.action === active.dataset.action
    )?.focus({ preventScroll: true });
  }
  restoreEntryRename();
  updateWorkspaceMotion();
  updateInspectorMotion();
}
// Keep toolbar and breadcrumb DOM nodes alive during background changes, including IME composition.
function renderFolderUpdate() {
  if (remoteFiles.active) return;
  const list = app.querySelector('.entries');
  if (!list) { render(); return; }
  const scroll = listingScroll(list);
  const focused = document.activeElement?.closest('.entry');
  const items = visible(documentState.entries, query);
  selectedPaths = new Set(documentState.selection);
  if (documentState.mode !== 'viewer') updateListing(items);
  const updated = app.querySelector('.entries');
  if (documentState.mode !== 'viewer') restoreListingScroll(updated, scroll);
  updateFolderTree();
  if (focused) [...updated.querySelectorAll('.entry')].find(entry =>
    entry.dataset.action === focused.dataset.action && entry.dataset.value === focused.dataset.value)?.focus({preventScroll: true});
  syncSelection(items);
  layout.observe();
  restoreEntryRename();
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

function notify(error) { notifyText(t(String(error))); }
function notifyText(text, persistent = false) {
  clearTimeout(noticeTimer);
  const opening = message.hidden;
  message.textContent = text;
  message.hidden = false;
  if (opening) playMotion(message, 'fromBottom');
  if (!persistent) noticeTimer = setTimeout(() => { message.hidden = true; }, 6000);
}
function send(name, value, targets) {
  const tab = activeTab;
  actionQueue = actionQueue.then(async () => {
    const oldPath = tab.document?.path ?? documentState?.path;
    if (typeof value === 'function') {
      if (tab !== activeTab) return false;
      value = value();
    }
    const snapshot = await invoke('dispatch', { action: name, value, targets, tabId: tauri ? tab.id : undefined });
    tab.document = snapshot;
    if (tab !== activeTab) return true;
    documentState = snapshot;
    if (remoteFiles.active && ['refresh', 'refreshWatched', 'navigate'].includes(name)) return true;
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
    return true;
  }).catch(error => {
    if (tab === activeTab && name === 'go' && pathDraft !== null) {
      const field = app.querySelector('#path-input');
      field?.setAttribute('aria-invalid', 'true');
      field?.focus();
    }
    notify(error);
    return false;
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
function findRenameEntry(path) {
  return [...app.querySelectorAll('button.entry[data-action=select][aria-pressed=true]')].find(row =>
    row.dataset.value === path && row.querySelector('.entry-filename'));
}
function restoreEntryRename() {
  if (!entryRename || entryRename.field.isConnected) return;
  const { path, field } = entryRename;
  const row = documentState.selected?.path === path ? findRenameEntry(path) : null;
  if (!row) { entryRename = null; return; }

  // Replace the button while editing to keep the two controls separate.
  const editor = document.createElement('div');
  editor.className = row.className + ' entry-editing';
  editor.append(...row.cloneNode(true).childNodes);
  editor.querySelector('.entry-filename').replaceWith(field);
  entryRename.row = row;
  row.replaceWith(editor);
  field.focus({ preventScroll: true });
}
function closeEntryRename(refocus = false) {
  const { field, row } = entryRename;
  entryRename = null;
  field.closest('.entry-editing')?.replaceWith(row);
  if (refocus) row.focus({ preventScroll: true });
}
function beginEntryRename(path) {
  const item = documentState.selected;
  if (entryRename || item?.path !== path || !findRenameEntry(path)) return false;
  lastPointer = null;
  const field = document.createElement('input');
  field.type = 'text';
  field.className = 'entry-rename-input';
  field.setAttribute('aria-label', t('rename'));
  field.autocomplete = 'off';
  field.autocapitalize = 'off';
  field.spellcheck = false;
  field.dir = 'auto';
  field.value = item.name;
  const edit = { path, field };
  entryRename = edit;

  field.addEventListener('blur', () => {
    queueMicrotask(() => {
      if (entryRename === edit && field.isConnected && document.activeElement !== field) closeEntryRename();
    });
  });
  field.addEventListener('input', () => field.removeAttribute('aria-invalid'));
  field.addEventListener('keydown', async event => {
    if (event.isComposing || event.keyCode === 229 || !['Enter', 'Escape'].includes(event.key)) return;
    event.preventDefault();
    if (field.readOnly) return;
    if (event.key === 'Escape' || field.value === item.name) { closeEntryRename(true); return; }

    field.readOnly = true;
    const renamed = await send('rename', field.value, [path]);
    if (renamed) {
      if (selectionAnchor === path) selectionAnchor = documentState.selected?.path;
      if (entryRename === edit) closeEntryRename(true);
      else if (document.activeElement === document.body) findRenameEntry(documentState.selected?.path)?.focus({ preventScroll: true });
    } else if (entryRename === edit && field.isConnected) {
      field.readOnly = false;
      field.setAttribute('aria-invalid', 'true');
      field.focus({ preventScroll: true });
    }
  });

  restoreEntryRename();
  const suffix = item.kind === 'file' ? filenameSuffix(item.name) : null;
  field.setSelectionRange(0, suffix?.index > 0 ? suffix.index : field.value.length);
  return true;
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
  const remoteLocation = name === 'remoteBookmarkAdd' ? remoteFiles.location : null;
  input.value = remoteLocation ? remoteLocation.server.slice(0, 120) : name === 'rename' ? (paths ? documentState.entries.find(e => e.path === paths[0]).name : selection.name) : name === 'go' ? documentState.path : '';
  dialog.returnValue = '';
  dialog.showModal();
  if (input.hidden) document.querySelector('#cancel').focus();
  else { input.focus(); input.select(); }
  dialog.addEventListener('close', () => {
    if (dialog.returnValue !== 'confirm') return;
    if (remoteLocation) {
      invoke('remote_bookmark_save', { name: input.value, path: remoteLocation.path, sessionId: remoteLocation.session_id })
        .then(() => notify('remoteBookmarkSaved')).catch(notify);
    } else send(name, input.hidden ? undefined : input.value, paths);
  }, { once: true });
}
function openListingEntry(path) {
  if (documentState.mode === 'viewerGrid' && documentState.entries.find(item => item.path === path)?.kind === 'file') {
    return send('mode', 'viewer', [path]);
  }
  return send('open', path);
}
function isListingBackground(element) {
  return element.matches('.entries, .list-table, .list-body, .column, .column-body, .viewer-stage, .viewer-strip, .entries .empty');
}
app.addEventListener('click', event => {
  if (event.button === 0 && !(mac && event.ctrlKey) && (event.detail === 0 || pressedListingBackground) &&
      isListingBackground(event.target)) {
    selectionAnchor = null;
    lastPointer = null;
    if (remoteFiles.active) {
      remoteFiles.select();
      syncSelection(visible(currentEntries(), query));
    } else {
      send('clear');
    }
    return;
  }
  if (openPathMenu(event)) return;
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
  if (name === 'inspectorConvert') { showInspectorConversion(event, target); return; }
  if (name === 'toggleSidebarGroup') { toggleSidebarGroup(value).catch(notify); return; }
  if (name === 'toggleSubmenus') { toggleSubmenus(); return; }
  if (name === 'toggleRail') { launcher.handle(name).catch(notify); return; }
  if (name === 'chooseHome' || name === 'resetHome') { launcher.setHome(null, name === 'chooseHome').catch(notify); return; }
  if (name === 'retryFont') { applyTypography(preferences, locale(), true); return; }
  if (['copy', 'cut', 'paste'].includes(name)) { editFiles(name); return; }
  if (name === 'ai') { openAiWindow(); return; }
  if (name === 'viewerStep') { send('select', value); return; }
  if (name === 'remote') { showServer().catch(notify); return; }
  if (name === 'toggleTabs') { toggleTabBar(); return; }
  if (name === 'folderTree') { toggleTree(); return; }
  if (name === 'newTab') { duplicateTab(); return; }
  if (name === 'selectTab') { selectTab(value); return; }
  if (name === 'closeTab') { closeTab(value); return; }
  if (name === 'parentFolder') { goToParent(); return; }
  if (name === 'back' || name === 'forward') { stepLocation(name === 'forward'); return; }
  if (name === 'navigate') { sidebarOpen = false; openLocal(value); return; }
  if (remoteFiles.active && name === 'mode') { remoteFiles.setMode(value); return; }
  if (remoteFiles.active && name === 'inspector') { remoteInfoVisible = !remoteInfoVisible; render(); return; }
  if (name === 'remoteBrowse') { browseServer(value); return; }
  if (name === 'remoteEntry') {
    const now = performance.now();
    const double = event.detail && lastPointer?.value === value && now - lastPointer.time < doubleClickDelay;
    lastPointer = double || !event.detail ? null : { value, time: now };
    remoteFiles.select(value);
    syncSelection(visible(currentEntries(), query));
    if (double) remoteFiles.open(remoteFiles.selected);
    return;
  }
  if (name === 'remoteOpen') { remoteFiles.open(remoteFiles.selected); return; }
  if (name === 'remoteRefresh') { remoteFiles.refresh(); return; }
  if (name === 'remoteDownload') { remoteFiles.download(remoteFiles.selected); return; }
  if (remoteFiles.active && ['remoteUpload', 'remoteUploadFolder', 'remoteBookmarkAdd', 'remoteQueue', 'remoteServerSettings', 'remoteDisconnect'].includes(name)) {
    menuOpen = false;
    render();
    if (name === 'remoteUpload' || name === 'remoteUploadFolder') remoteFiles.upload(name === 'remoteUploadFolder');
    if (name === 'remoteBookmarkAdd') promptFor(name);
    if (name === 'remoteQueue') remotePanels.open();
    if (name === 'remoteServerSettings') openPreferences('server');
    if (name === 'remoteDisconnect') remoteFiles.disconnect().catch(notify);
    return;
  }
  if (name === 'serverBookmark') { openServerBookmark(value).catch(notify); return; }
  if (name === 'remoteBookmarkRegister') { openPreferences('server', null, true); return; }
  if (name === 'remoteBookmarkImport' || name === 'remoteBookmarkExport') {
    bookmarkFile(name === 'remoteBookmarkImport').catch(notify);
    return;
  }
  if (name === 'transferQueue') { remotePanels.open(); return; }
  if (name === 'settings') { openPreferences(); return; }
  if (name === 'preferenceSection') {
    preferenceSection = value;
    render();
    app.querySelector('.preferences-side [aria-current]')?.focus();
    return;
  }
  if (name === 'actions') {
    menuOpen = !menuOpen;
    render();
    if (menuOpen) playMotion(app.querySelector('.file-actions .settings'), 'popup');
    return;
  }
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
    const double = event.detail && lastPointer?.value === value && now - lastPointer.time < doubleClickDelay;
    lastPointer = double || !event.detail ? null : { value, time: now };
    if (double) openListingEntry(value);
    else if (event.detail && event.target.closest('.entry-filename') && documentState.selected?.path === value) {
      // A second click within this window still opens the item.
      entryRenameTimer = setTimeout(() => beginEntryRename(value), doubleClickDelay);
    } else send('select', value);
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
  if (['mkdir', 'rename', 'trash', 'go'].includes(name)) { render(); promptFor(name); return; }
  send(name, value);
});
app.addEventListener('submit', event => {
  if (event.target.matches('.address-line')) {
    event.preventDefault();
    const path = event.target.querySelector('input').value;
    if (remoteFiles.active) browseServer(path);
    else send('go', path);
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
  const items = visible(currentEntries(), query);
  updateListing(items);
  layout.observe();
  updateStatus(items);
  if (remoteFiles.active) {
    if (remoteFiles.selected && !items.some(item => item.path === remoteFiles.selected.path)) {
      remoteFiles.select();
      syncSelection(items);
    }
    return;
  }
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
  pressedListingBackground = isListingBackground(event.target);
  clearTimeout(entryRenameTimer);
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
  clearTimeout(entryRenameTimer);
  if (event.defaultPrevented || event.isComposing || document.querySelector('dialog[open]')) return;
  const key = event.key.toLowerCase();
  const closeShortcut = (mac ? event.metaKey : event.ctrlKey) && key === 'w' && !event.altKey && !event.shiftKey;
  if ((isAiWindow && key === 'escape') || (app.querySelector('.window-bar') && closeShortcut)) {
    event.preventDefault();
    if (closeShortcut && tabs.length > 1 && !floating && !isPreferences) closeTab(activeTab.id);
    else closeCurrentWindow();
    return;
  }
  if (!documentState || floating || isPreferences) return;
  if (tauri && (mac ? event.metaKey : event.ctrlKey) && key === 't' && !event.altKey) {
    event.preventDefault();
    duplicateTab();
    return;
  }
  if (tauri && tabs.length > 1 && ((event.ctrlKey && key === 'tab') ||
      (event.target.matches('.file-tab-select') && ['arrowleft', 'arrowright', 'home', 'end'].includes(key)))) {
    event.preventDefault();
    const index = tabs.indexOf(activeTab);
    const direction = key === 'arrowleft' || event.shiftKey ? -1 : 1;
    const next = key === 'home' ? 0 : key === 'end' ? tabs.length - 1 : (index + direction + tabs.length) % tabs.length;
    selectTab(tabs[next].id);
    return;
  }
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
  if (remoteFiles.active) {
    if (key === 'f5') { event.preventDefault(); remoteFiles.refresh(); }
    if (event.altKey && ['arrowleft', 'arrowright', 'arrowup'].includes(key)) {
      event.preventDefault();
      if (key === 'arrowup') goToParent();
      else stepLocation(key === 'arrowright');
      return;
    }
    const entry = event.target.closest('[data-action=remoteEntry]');
    if (entry && key === 'enter') { event.preventDefault(); remoteFiles.open(remoteFiles.getEntry(entry.dataset.value)); }
    return;
  }
  if (event.altKey && ['arrowleft', 'arrowright'].includes(key)) {
    event.preventDefault();
    stepLocation(key === 'arrowright');
    return;
  }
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
  if (key === 'f2' && !demo && documentState.selected) {
    event.preventDefault();
    if (!beginEntryRename(documentState.selected.path)) promptFor('rename');
  }
  if (key === 'f5') { event.preventDefault(); send('refresh'); }
  if (event.altKey && ['arrowleft', 'arrowright', 'arrowup'].includes(key)) {
    event.preventDefault();
    if (key === 'arrowup') goToParent();
    else stepLocation(key === 'arrowright');
  }
  const row = event.target.closest('[data-action=select]');
  if (row && key === 'enter') {
    event.preventDefault();
    openListingEntry(row.dataset.value);
  }
  if (row?.closest('.grid-items, .viewer-grid') && !event.altKey && !event.ctrlKey && !event.metaKey &&
      ['arrowleft', 'arrowright', 'arrowup', 'arrowdown'].includes(key)) {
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
  if (event.key === 'strata-preferences') {
    const previous = preferences;
    loadPreferences();
    const otherChanged = Object.keys(preferences).some(key =>
      !motionPreferenceFields.has(key) && preferences[key] !== previous[key]);
    if (otherChanged) {
      applyPreferences();
      render();
    } else applyMotionPreferences();
  }
});
observeInterfaceMotion();
if (isPreferences && tauri) observePreferencesSize(app, invoke, notify);
if (tauri && !isAiWindow) {
  await tauri.event.listen('conversion-settings-changed', () => conversion.refresh().catch(notify));
  await tauri.event.listen('conversion-engine-download', ({ payload }) => conversion.download(payload));
  if (!isPreferences) await conversion.refresh().catch(notify);
}
render();
if (isPreferences) { await launcher.load().catch(notify); render(); }
if (isPreferences && tauri) {
  await tauri.event.listen('preferences-bookmark', ({ payload }) => {
    const [id, edit, sessionId] = payload;
    pendingBookmark = { id, edit, sessionId };
    preferenceSection = 'server';
    render();
  });
  await tauri.event.listen('preferences-section', ({ payload }) => {
    if (sectionIds.includes(payload)) {
      if (payload === 'server') pendingBookmark = { id: null, edit: false };
      preferenceSection = payload;
      render();
    }
  });
  await tauri.event.listen('remote-session-changed', () => {
    if (preferenceSection === 'server') remoteSettings.show().catch(notify);
  });
  await tauri.event.listen('remote-bookmarks-changed', () => {
    if (preferenceSection === 'server') remoteSettings.refreshBookmarks().catch(notify);
  });
}
if (!isPreferences && !isAiWindow) try {
  if (tauri) {
    const owner = tauri.window.getCurrentWindow().label.replace(/^inspector-/, '');
    await tauri.event.listen('document-change-' + owner, ({payload}) => {
      if (floating || ((!payload.tab_id || payload.tab_id === activeTab.id) && documentState?.inspector !== payload.inspector)) {
        documentState = payload;
        activeTab.document = payload;
        render();
      }
    });
    if (!floating) {
      [tabBarVisible, treeVisible, submenusHidden] = await Promise.all([
        invoke('file_tab_bar_visibility', { toggle: false }),
        invoke('folder_tree_visibility', { toggle: false }),
        invoke('file_submenus_visibility', { toggle: false })
      ]);
      await tauri.event.listen('remote-bookmarks-changed', () => reloadServerBookmarks().catch(notify));
      await tauri.event.listen('remote-session-changed', ({payload}) => {
        if (payload?.connected === false) sessionEnded(payload.session_id);
      });
      await tauri.event.listen('remote-location-opened', ({payload}) => revealServer(payload),
        { target: { kind: 'WebviewWindow', label: owner } });
      await tauri.event.listen('remote-upload-finished', ({payload}) => {
        for (const tab of tabs) {
          if (tab.remote.location?.session_id !== payload) continue;
          if (tab === activeTab) tab.remote.refresh(payload);
          else tab.remoteDirty = true;
        }
      });
      await tauri.event.listen('remote-jobs-changed', remotePanels.update);
      await reloadServerBookmarks().catch(notify);
      await listenForFolderUpdates(owner);
      installFileDrag(app, invoke, send, () => remoteFiles.active ? null : documentState, notify);
      installSidebarOrder(app, moveSidebarItem, notify);
      await tauri.event.listen('sidebar-groups-change', ({ payload }) => applySidebarGroups(payload));
      await tauri.event.listen('sidebar-order-change', ({ payload }) => {
        sidebarOrder = payload;
        if (documentState) render();
      });
      await tauri.event.listen('files-changed', ({payload: [source, folders]}) => {
        if (!documentState) return;
        folderTree.invalidate(folders);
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
  sidebarOrder = launcher.sidebarOrder();
  collapsedSidebarGroups = new Set(launcher.collapsedGroups());
  documentState = demo && params.has('folder') ? await invoke('dispatch', { action: 'go', value: params.get('folder') }) : await invoke('snapshot');
  activeTab.document = documentState;
  if (documentState.tab_id) activeTab.id = documentState.tab_id;
  render();
} catch (error) { notify(error); }
