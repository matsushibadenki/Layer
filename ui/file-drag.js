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
  function pathsFor(row) {
    const selected = state().selection;
    return selected.includes(row.dataset.value) ? [...selected] : [row.dataset.value];
  }
  function register(paths) {
    // Custom-scheme WebViews may omit randomUUID while still offering getRandomValues.
    const bytes = crypto.getRandomValues(new Uint8Array(16));
    bytes[6] = (bytes[6] & 15) | 64;
    bytes[8] = (bytes[8] & 63) | 128;
    const hex = Array.from(bytes, byte => byte.toString(16).padStart(2, '0')).join('');
    const token = [hex.slice(0,8), hex.slice(8,12), hex.slice(12,16), hex.slice(16,20), hex.slice(20)].join('-');
    return { token, ready: invoke('begin_file_drag', { token, paths }) };
  }
  let gesture;
  app.addEventListener('dragstart', event => {
    gesture = null;
    const row = event.target.closest('.entry[draggable=true]');
    if (!row) return;
    const {token, ready} = register(pathsFor(row));
    event.dataTransfer.setData(format, token);
    event.dataTransfer.setData('text/plain', prefix + token);
    event.dataTransfer.effectAllowed = 'copyMove';
    ready.catch(notify);
  });
  // WebKitGTK can suppress HTML dragstart when Shift is already held on
  // mouse-down. Keep Shift-click range selection intact until the mouse travels.
  if (/Linux/.test(navigator.platform)) {
    app.addEventListener('mousedown', event => {
      const row = event.target.closest('.entry[draggable=true]');
      if (event.button === 0 && event.shiftKey && row) {
        gesture = { paths: pathsFor(row), x: event.clientX, y: event.clientY, moved: false };
      }
    });
    function cancelGesture() {
      if (gesture) highlight(null);
      gesture = null;
    }
    app.addEventListener('mousemove', event => {
      if (!gesture) return;
      if (!(event.buttons & 1) || !event.shiftKey) { cancelGesture(); return; }
      if (Math.hypot(event.clientX - gesture.x, event.clientY - gesture.y) >= 6) gesture.moved = true;
      if (gesture.moved) highlight(destination(event.target)?.element);
    });
    app.addEventListener('mouseup', event => {
      const paths = gesture?.moved && event.button === 0 && event.shiftKey ? gesture.paths : null;
      cancelGesture();
      const target = paths && destination(event.target);
      if (!target || paths.includes(target.path)) return;
      const { token, ready } = register(paths);
      ready.then(() => send('dropFiles', JSON.stringify({ token, target: target.path, moving: true }))).catch(notify);
    });
    app.addEventListener('mouseleave', cancelGesture);
    window.addEventListener('blur', cancelGesture);
    window.addEventListener('keydown', event => { if (event.key === 'Escape') cancelGesture(); });
  }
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
