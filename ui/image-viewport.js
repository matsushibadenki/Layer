const clamp = (value, min, max) => Math.max(min, Math.min(value, max));
let active;
const observer = new ResizeObserver(() => active?.layout());

document.addEventListener('layer-image-pinch', event => {
  if (!active || document.querySelector('dialog[open]')) return;
  const [x, y, factor] = event.detail;
  const rect = active.surface.getBoundingClientRect();
  if (x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom) {
    active.zoom(factor, x, y);
  }
});

export function resetImageViewport(surface) {
  if (active?.surface === surface) active.reset();
}

export function syncImageViewport(surface, media, invoke) {
  if (active?.surface === surface) return;
  observer.disconnect();
  active = null;
  if (!(media instanceof HTMLImageElement)) return;

  let scale = 1;
  let x = 0;
  let y = 0;
  let drag;
  let gestureScale;
  let registered;
  const native = Boolean(window.__TAURI__) && !/Win/i.test(navigator.platform);

  function draw() {
    const width = surface.clientWidth;
    const height = surface.clientHeight;
    if (!media.naturalWidth || !media.naturalHeight || !width || !height) return;
    const fit = Math.min(width / media.naturalWidth, height / media.naturalHeight);
    const maxX = Math.max(0, (media.naturalWidth * fit * scale - width) / 2);
    const maxY = Math.max(0, (media.naturalHeight * fit * scale - height) / 2);
    x = clamp(x, -maxX, maxX);
    y = clamp(y, -maxY, maxY);
    media.style.transform = scale === 1 ? '' : 'translate(' + x + 'px, ' + y + 'px) scale(' + scale + ')';
    surface.toggleAttribute('data-zoomed', scale > 1);
  }

  function layout() {
    draw();
    if (!native || !surface.isConnected || !media.naturalWidth) return;
    const { left, top, right, bottom } = surface.getBoundingClientRect();
    const rect = [left, top, right, bottom].join(',');
    if (registered === rect) return;
    registered = rect;
    invoke('set_image_pinch_region', {
      path: surface.dataset.viewerPath, region: { left, top, right, bottom }
    }).catch(() => { if (registered === rect) registered = undefined; });
  }

  function zoom(factor, clientX, clientY) {
    if (!media.naturalWidth || !Number.isFinite(factor) || factor <= 0) return;
    const next = clamp(scale * factor, 1, 8);
    if (next === scale) return;
    const rect = surface.getBoundingClientRect();
    const anchorX = Number.isFinite(clientX) ? clientX - (rect.left + rect.right) / 2 : 0;
    const anchorY = Number.isFinite(clientY) ? clientY - (rect.top + rect.bottom) / 2 : 0;
    x = anchorX + (x - anchorX) * next / scale;
    y = anchorY + (y - anchorY) * next / scale;
    scale = next;
    draw();
  }

  surface.addEventListener('wheel', event => {
    if (!event.ctrlKey || !media.naturalWidth) return;
    event.preventDefault();
    const unit = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? surface.clientHeight : 1;
    zoom(Math.exp(clamp(-event.deltaY * unit / 150, -.5, .5)), event.clientX, event.clientY);
  }, { passive: false });
  surface.addEventListener('gesturestart', event => {
    if (!media.naturalWidth) return;
    event.preventDefault();
    gestureScale = 1;
  }, { passive: false });
  surface.addEventListener('gesturechange', event => {
    if (!gestureScale || !Number.isFinite(event.scale) || event.scale <= 0) return;
    event.preventDefault();
    zoom(event.scale / gestureScale, event.clientX, event.clientY);
    gestureScale = event.scale;
  }, { passive: false });
  surface.addEventListener('gestureend', event => {
    if (gestureScale) event.preventDefault();
    gestureScale = undefined;
  }, { passive: false });

  surface.addEventListener('pointerdown', event => {
    if (event.button !== 0 || !event.isPrimary || scale <= 1) return;
    event.preventDefault();
    surface.setPointerCapture(event.pointerId);
    drag = { id: event.pointerId, x: event.clientX, y: event.clientY };
    surface.setAttribute('data-panning', '');
  });
  surface.addEventListener('pointermove', event => {
    if (drag?.id !== event.pointerId) return;
    x += event.clientX - drag.x;
    y += event.clientY - drag.y;
    drag.x = event.clientX;
    drag.y = event.clientY;
    draw();
  });
  for (const type of ['pointerup', 'pointercancel', 'lostpointercapture']) {
    surface.addEventListener(type, event => {
      if (drag?.id !== event.pointerId) return;
      drag = null;
      surface.removeAttribute('data-panning');
    });
  }
  media.addEventListener('load', layout, { once: true });
  function reset() {
    scale = 1;
    x = 0;
    y = 0;
    layout();
  }

  active = { surface, layout, zoom, reset };
  observer.observe(surface);
  layout();
}
