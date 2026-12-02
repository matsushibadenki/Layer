import { driveRoots } from './remote.js';

const validComponent = component => !/[\\/\0\r\n]/.test(component) && component !== '.' && component !== '..';

export function remoteWorkspace(invoke, t, redraw, notify) {
  let current;
  let entries = [];
  let selected;
  let history = [];
  let cursor = 0;
  let showing = false;
  let revision = 0;
  let browsing = false;
  let refreshing = false;
  let transferring = false;
  let mode = 'list';

  function displayName(name, root = false) {
    return root && Object.hasOwn(driveRoots, name) ? t(driveRoots[name]) : name;
  }
  function crumbs() {
    const result = [['/', current.server]];
    let path = '';
    for (const [index, component] of current.path.split('/').filter(Boolean).entries()) {
      path += '/' + component;
      result.push([path, displayName(current.google_path?.[index] ?? component, Boolean(current.google_path) && index === 0)]);
    }
    result.at(-1)[0] = current.path;
    return result;
  }
  function setListing(listing, preserveSelection = false) {
    const previous = preserveSelection ? selected?.component : undefined;
    current = listing;
    entries = listing.entries.map((entry, index) => {
      const component = entry.path_component ?? entry.name;
      const kind = entry.file_type === 'Directory' ? 'folder' : entry.file_type === 'File' ? 'file' : 'other';
      const modified = Date.parse(entry.modified || '');
      const root = Boolean(listing.google_path) && listing.path === '/';
      return { path: String(index), component, kind, name: entry.name, root,
        bytes: kind === 'folder' ? null : entry.size, modified: Number.isFinite(modified) ? modified / 1000 : null,
        permissions: entry.permissions, valid: validComponent(component) };
    });
    selected = entries.find(item => item.component === previous);
  }
  function enter(listing, preferredMode) {
    history = [listing.path];
    cursor = 0;
    showing = true;
    revision++;
    if (preferredMode) mode = preferredMode === 'grid' ? 'grid' : 'list';
    setListing(listing);
    redraw(true);
  }
  function clear() {
    current = undefined;
    selected = undefined;
    entries = [];
    showing = false;
    revision++;
  }
  async function browse(path, nextCursor = null) {
    if (!showing || browsing) return false;
    browsing = true;
    const observed = revision;
    try {
      const result = await invoke('browse_remote', { path, sessionId: current.session_id });
      if (observed !== revision) return false;
      const moved = result.path !== current.path;
      if (nextCursor !== null) cursor = nextCursor;
      else if (moved) history.splice(++cursor, history.length, result.path);
      setListing(result, !moved);
      redraw(moved);
      return true;
    } finally {
      browsing = false;
      if (refreshing) {
        refreshing = false;
        refresh();
      }
    }
  }
  function refresh(sessionId = current?.session_id) {
    if (!showing || current.session_id !== sessionId) return;
    if (browsing) refreshing = true;
    else browse(current.path).catch(notify);
  }
  function step(forward) {
    const next = cursor + (forward ? 1 : -1);
    if (next >= 0 && next < history.length) browse(history[next], next).catch(notify);
  }
  function localized(item) {
    return item?.root ? { ...item, name: displayName(item.name, true) } : item;
  }
  function canDownload(item) {
    return Boolean(item?.valid && ['folder', 'file'].includes(item.kind) &&
      !(item.kind === 'folder' && current.google_path && current.path === '/'));
  }
  function canOpen(item) {
    return Boolean(item?.valid && (item.kind === 'folder' || item.kind === 'file'));
  }
  async function transfer(command, extra) {
    if (transferring) return;
    transferring = true;
    try {
      const added = await invoke(command, { path: current.path, sessionId: current.session_id, ...extra });
      if (added) notify('remoteQueueAdded');
    } catch (error) { notify(error); }
    finally { transferring = false; }
  }
  function download(item) {
    if (canDownload(item)) transfer('queue_remote_download', { component: item.component, folder: item.kind === 'folder' });
  }
  function folderPath(item) {
    return item?.valid && item.kind === 'folder' ? (current.path === '/' ? '' : current.path) + '/' + item.component : null;
  }
  function treeChildren(listing = current) {
    const prefix = listing.path === '/' ? '' : listing.path;
    return listing.entries.flatMap(entry => {
      const component = entry.path_component ?? entry.name;
      if (entry.file_type !== 'Directory' || !validComponent(component)) return [];
      return [{ path: prefix + '/' + component, name: displayName(entry.name, Boolean(listing.google_path) && !prefix) }];
    });
  }
  async function treeFolders(path) {
    return treeChildren(await invoke('browse_remote', { path, sessionId: current.session_id, remember: false }));
  }
  function open(item) {
    if (!canOpen(item)) return;
    if (item.kind === 'folder') {
      browse(folderPath(item)).catch(notify);
    } else if (current.google_path) {
      invoke('open_google_drive_file', { component: item.component, path: current.path, sessionId: current.session_id }).catch(notify);
    } else download(item);
  }
  return {
    get active() { return showing; },
    get mode() { return mode; },
    get entries() { return current?.google_path && current.path === '/' ? entries.map(localized) : entries; },
    get selected() { return localized(selected); },
    get location() { return current; },
    get canBack() { return showing && cursor > 0; },
    get canForward() { return showing && cursor + 1 < history.length; },
    enter, clear, browse, refresh, step, canOpen, canDownload, open, download, folderPath, crumbs, treeChildren, treeFolders,
    select(id) { selected = entries.find(item => item.path === id); },
    getEntry(id) { return localized(entries.find(item => item.path === id)); },
    setMode(next) { mode = next; redraw(false); },
    upload(folder) { if (current.can_upload) transfer('queue_remote_upload', { folder }); },
    disconnect() { return invoke('disconnect_remote', { sessionId: current.session_id }); }
  };
}
