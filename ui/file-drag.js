const format = 'application/x-layer-files';
const prefix = 'layer-files:';

export function installFileDrag(app, invoke, send, state, notify) {
  let highlighted;
  function highlight(element) {
    if (highlighted === element) return;
    highlighted?.classList.remove('file-drop-target');
    highlighted = element;
    element?.classList.add('file-drop-target');
  }
  function destination(element) {
    const doc = state();
    const surface = element.closest('.entries, .folder-heading');
    if (!surface || !doc) return;
    const folder = element.closest('[data-entry-kind="folder"]');
    const column = element.closest('.column');
    const path = folder?.dataset.value ?? column?.dataset.folder ?? doc.path;
    if (path === doc.path || doc.entries.some(entry => entry.kind === 'folder' && entry.path === path)) {
      return { path, element: folder ?? column ?? surface };
    }
  }
  app.addEventListener('dragstart', event => {
    const row = event.target.closest('.entry[draggable=true]');
    if (!row) return;
    const selected = state().selection;
    const paths = selected.includes(row.dataset.value) ? selected : [row.dataset.value];
    // Custom-scheme WebViews may omit randomUUID while still offering getRandomValues.
    const bytes = crypto.getRandomValues(new Uint8Array(16));
    bytes[6] = (bytes[6] & 15) | 64;
    bytes[8] = (bytes[8] & 63) | 128;
    const hex = Array.from(bytes, byte => byte.toString(16).padStart(2, '0')).join('');
    const token = [hex.slice(0,8), hex.slice(8,12), hex.slice(12,16), hex.slice(16,20), hex.slice(20)].join('-');
    event.dataTransfer.setData(format, token);
    event.dataTransfer.setData('text/plain', prefix + token);
    event.dataTransfer.effectAllowed = 'copyMove';
    invoke('begin_file_drag', { token, paths }).catch(notify);
  });
  function accept(event) {
    const types = Array.from(event.dataTransfer.types);
    const target = (types.includes(format) || types.includes('text/plain')) && destination(event.target);
    highlight(target?.element);
    if (!target) return;
    event.preventDefault();
    event.dataTransfer.dropEffect = event.shiftKey ? 'move' : 'copy';
  }
  app.addEventListener('dragenter', accept);
  app.addEventListener('dragover', accept);
  app.addEventListener('dragleave', event => {
    if (!event.relatedTarget || !app.contains(event.relatedTarget)) highlight(null);
  });
  app.addEventListener('dragend', () => highlight(null));
  app.addEventListener('drop', event => {
    highlight(null);
    const target = destination(event.target);
    if (!target) return;
    event.preventDefault();
    const plain = event.dataTransfer.getData('text/plain');
    const token = event.dataTransfer.getData(format) || (plain.startsWith(prefix) && plain.slice(prefix.length));
    if (token) send('dropFiles', JSON.stringify({token, target: target.path, moving: event.shiftKey}));
  });
}
