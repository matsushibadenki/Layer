import { icon } from './icons.js';

export function viewerTileArtwork(item, fallback, attr) {
  const kind = item.viewer_kind;
  if (kind !== 'image' && kind !== 'video') return '<span class="viewer-artwork">' + fallback + '</span>';
  const key = JSON.stringify([item.path, item.bytes, item.modified, item.permissions?.version]);
  return '<span class="viewer-artwork" data-thumbnail="' + attr(key) + '" data-kind="' + kind + '">' +
    fallback + '<img alt="" draggable="false" hidden>' +
    (kind === 'video' ? '<span class="viewer-play-mark" hidden>' + icon('play') + '</span>' : '') + '</span>';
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

async function captureThumbnail(url, video) {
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
    const scale = Math.min(1, 320 / width, 200 / height);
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
    let captured;
    try {
      const { url, token } = await invoke('viewer_thumbnail', { path: tile.closest('button').dataset.value });
      try {
        if (slots.has(key)) captured = await captureThumbnail(url, tile.dataset.kind === 'video').catch(() => null);
      } finally {
        await invoke('release_viewer_thumbnail', { token }).catch(() => {});
      }
    } catch {
      // The folder or mode can change while the request is queued.
    }
    if (captured !== undefined) {
      const url = captured && URL.createObjectURL(captured);
      cache.set(key, url);
      if (cache.size > 180) {
        const oldest = cache.keys().next().value;
        const expired = cache.get(oldest);
        if (expired) URL.revokeObjectURL(expired);
        cache.delete(oldest);
      }
      const current = slots.get(key);
      if (current) paint(current, url);
    }
    working.delete(key);
    drain();
  }

  function drain() {
    while (working.size < 2 && queue.size) {
      const key = queue.values().next().value;
      queue.delete(key);
      const tile = slots.get(key);
      if (!tile?.isConnected || working.has(key) || cache.has(key)) continue;
      working.add(key);
      load(key, tile);
    }
  }

  const observer = new IntersectionObserver(entries => {
    for (const { target, isIntersecting } of entries) {
      const key = target.dataset.thumbnail;
      if (slots.get(key) !== target) continue;
      if (isIntersecting) queue.add(key);
      else queue.delete(key);
    }
    drain();
  });

  return root => {
    observer.disconnect();
    queue.clear();
    slots = new Map([...root.querySelectorAll('[data-thumbnail]')].map(tile => [tile.dataset.thumbnail, tile]));
    for (const [key, tile] of slots) {
      if (cache.has(key)) paint(tile, cache.get(key));
      else observer.observe(tile);
    }
  };
}
