import { icon } from './icons.js';
import { viewerIsImage } from './viewer.js';

export function viewerTileArtwork(item, fallback, attr, source = 'gallery') {
  return previewArtwork(item, fallback, attr, source);
}

export function inspectorArtwork(item, fallback, attr, source) {
  return previewArtwork(item, fallback, attr, source);
}

function previewArtwork(item, fallback, attr, source) {
  const kind = item.viewer_kind;
  const icons = source === 'icons';
  const pane = source === 'inspector' || source === 'column';
  if (!viewerIsImage(kind) && (source === 'inspector' || kind !== 'video')) {
    return icons ? fallback : '<span class="viewer-artwork">' + fallback + '</span>';
  }
  const key = JSON.stringify([item.path, item.bytes, item.modified, item.permissions?.version, source === 'column']);
  const css = pane ? 'inspector-artwork' : icons ? 'tile-thumbnail' : 'viewer-artwork';
  return '<span class="' + css + '" data-thumbnail="' + attr(key) + '" data-thumb-path="' + attr(item.path) +
    '" data-kind="' + kind + '"' + (pane ? ' data-preview-source="' + source + '"' : '') + '>' +
    fallback + '<img alt="' + (pane ? attr(item.name) : '') + '" draggable="false" hidden>' +
    (kind === 'video' && !icons ? '<span class="viewer-play-mark" hidden>' + icon('play') + '</span>' : '') + '</span>';
}

function waitFor(source, event, ready = () => false) {
  if (ready()) return Promise.resolve();
  return new Promise((resolve, reject) => {
    const end = error => {
      clearTimeout(timer);
      source.removeEventListener(event, loaded);
      source.removeEventListener('error', failed);
      if (error) reject(error);
      else resolve();
    };
    const loaded = () => end();
    const failed = () => end(new Error('Preview could not be decoded'));
    const timer = setTimeout(failed, 4500);
    source.addEventListener(event, loaded, { once: true });
    source.addEventListener('error', failed, { once: true });
  });
}

async function captureThumbnail(url, video, column) {
  const source = document.createElement(video ? 'video' : 'img');
  source.crossOrigin = 'anonymous';
  if (video) {
    source.muted = true;
    source.playsInline = true;
    source.preload = 'auto';
    source.className = 'thumbnail-decoder';
    source.setAttribute('aria-hidden', 'true');
    document.body.append(source);
  }
  try {
    const loaded = waitFor(source, video ? 'loadedmetadata' : 'load');
    source.src = url;
    await loaded;
    if (video) {
      if (Number.isFinite(source.duration) && source.duration > .15) {
        const seeking = waitFor(source, 'seeked');
        source.currentTime = Math.min(1, source.duration * .15);
        await seeking;
      }
      await waitFor(source, 'loadeddata', () => source.readyState >= 2);
    }
    const width = video ? source.videoWidth : source.naturalWidth;
    const height = video ? source.videoHeight : source.naturalHeight;
    if (!width || !height) return null;
    const scale = Math.min(1, (column ? 1280 : 320) / width, (column ? 1024 : 200) / height);
    const canvas = document.createElement('canvas');
    canvas.width = Math.max(1, Math.round(width * scale));
    canvas.height = Math.max(1, Math.round(height * scale));
    const ctx = canvas.getContext('2d');
    if (!ctx) return null;
    ctx.drawImage(source, 0, 0, canvas.width, canvas.height);
    return await new Promise(resolve => canvas.toBlob(resolve, 'image/webp', .82));
  } finally {
    source.removeAttribute('src');
    if (video) {
      source.load();
      source.remove();
    }
  }
}

export function createViewerThumbnails(invoke) {
  const cache = new Map();
  const columnCache = new Map();
  const cacheFor = tile => tile.dataset.previewSource === 'column' ? columnCache : cache;
  const working = new Set();
  const queue = new Set();
  let slots = new Map();

  function paint(tile, url) {
    if (!url) return;
    const thumbnail = tile.querySelector('img');
    thumbnail.src = url;
    thumbnail.hidden = false;
    tile.firstElementChild.setAttribute('hidden', '');
    if (tile.lastElementChild !== thumbnail) tile.lastElementChild.hidden = false;
  }

  async function load(key, tile) {
    const column = tile.dataset.previewSource === 'column';
    let captured;
    try {
      const { url, token } = await invoke('viewer_thumbnail', {
        path: tile.dataset.thumbPath,
        inspector: tile.dataset.previewSource === 'inspector',
        column
      });
      try {
        if (slots.has(key)) captured = await captureThumbnail(url, tile.dataset.kind === 'video', column).catch(() => null);
      } finally {
        await invoke('release_viewer_thumbnail', { token }).catch(() => {});
      }
    } catch {
      // The folder or mode can change while the request is queued.
    }
    if (captured !== undefined) {
      const url = captured && URL.createObjectURL(captured);
      const entries = cacheFor(tile);
      entries.set(key, url);
      if (entries.size > (column ? 4 : 180)) {
        const oldest = entries.keys().next().value;
        const expired = entries.get(oldest);
        if (expired) URL.revokeObjectURL(expired);
        entries.delete(oldest);
      }
      for (const current of slots.get(key) || []) paint(current, url);
    }
    working.delete(key);
    drain();
  }

  function drain() {
    while (working.size < 2 && queue.size) {
      const tile = queue.values().next().value;
      queue.delete(tile);
      const key = tile.dataset.thumbnail;
      if (!tile.isConnected || working.has(key) || cacheFor(tile).has(key)) continue;
      working.add(key);
      load(key, tile);
    }
  }

  const observer = new IntersectionObserver(entries => {
    for (const { target, isIntersecting } of entries) {
      const key = target.dataset.thumbnail;
      if (!slots.get(key)?.includes(target)) continue;
      if (isIntersecting) queue.add(target);
      else queue.delete(target);
    }
    drain();
  });

  return root => {
    observer.disconnect();
    queue.clear();
    slots = new Map();
    for (const tile of root.querySelectorAll('[data-thumbnail]')) {
      const key = tile.dataset.thumbnail;
      if (!slots.has(key)) slots.set(key, []);
      slots.get(key).push(tile);
      const entries = cacheFor(tile);
      if (entries.has(key)) paint(tile, entries.get(key));
      else observer.observe(tile);
    }
  };
}
