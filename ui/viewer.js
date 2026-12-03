import { icon } from './icons.js';
import { playMotion } from './motion.js';
import { resetImageViewport, syncImageViewport } from './image-viewport.js';

export const viewerGlyphs = { image: 'pictures', vector: 'pictures', project: 'pictures', pdf: 'file', video: 'movie', audio: 'music' };

export function viewerIsImage(kind) { return ['image', 'vector', 'project', 'pdf'].includes(kind); }

export function viewerListing(items, state, { escape, attr, label, button, row, date, size }) {
  const index = items.findIndex(item => state.selection.length === 1 && item.path === state.selection[0]);
  const selected = items[index];
  const arrows = ['previousPreview', 'nextPreview'].map((key, i) => {
    const target = items[i === 0 ? index - 1 : index + 1];
    return button(key, i === 0 ? 'back' : 'forward', { name: 'viewerStep', value: target?.path, disabled: !target });
  }).join('');
  const header = '<div class="viewer-heading"><span dir="auto">' + (selected ? escape(selected.name) : '') +
    '</span><div class="viewer-nav">' + arrows + '</div></div>';
  const strip = '<div class="viewer-strip" role="group" aria-label="' + label('viewerItems') + '">' +
    items.map(item => row(item, 'viewer-tile')).join('') + '</div>';
  const pane = (body, key) => '<div class="viewer-stage" data-viewer-key="' + attr(key) + '">' + body + '</div>';
  if (!selected) {
    return '<div class="entries viewer">' + header +
      pane('<p class="empty">' + label(items.length ? 'noSelection' : 'empty') + '</p>', '') + strip + '</div>';
  }

  const kind = selected.viewer_kind;
  const image = viewerIsImage(kind);
  const path = selected.path;
  const labelKey = { image: 'viewerImage', vector: 'viewerVector', project: 'viewerProject', pdf: 'viewerPdf', video: 'viewerVideo', audio: 'viewerAudio' }[kind] || selected.kind;
  const open = '<button class="ai-control" type="button" data-action="open" data-value="' + attr(path) + '">' +
    label('open') + '</button>';
  const details = '<div class="viewer-details"><span>' + label(labelKey) + (selected.bytes == null ? '' : ' · ' + escape(size(selected.bytes))) +
    (selected.modified == null ? '' : ' · ' + escape(date(selected.modified))) + '</span>' + open + '</div>';
  const status = '<p class="viewer-message" role="status" data-error="' + label('viewerUnavailable') + '">' +
    label('loading') + '</p>';
  let content;
  if (image) {
    content = '<img class="viewer-media" alt="' + attr(selected.name) + '" draggable="false">' + status;
  } else if (kind === 'video') {
    content = '<video class="viewer-media" controls playsinline preload="metadata" aria-label="' + attr(selected.name) + '"></video>' + status;
  } else if (kind === 'audio') {
    content = '<div class="viewer-audio">' + icon('music') + '<audio class="viewer-media" controls preload="metadata" aria-label="' +
      attr(selected.name) + '"></audio></div>' + status;
  } else if (selected.kind === 'file' && state.preview != null) {
    content = '<pre class="viewer-text">' + escape(state.preview) + '</pre>';
  } else {
    content = '<div class="viewer-file">' + icon(selected.kind) +
      (selected.kind === 'folder' ? '' : '<p>' + label('viewerFileInfo') + '</p>') + '</div>';
  }
  const pages = kind === 'pdf' ? '<div class="pdf-page-controls" role="group" aria-label="' + label('pdfPages') + '" hidden>' +
    '<button type="button" class="tool" data-pdf-step="-1" title="' + label('previousPage') + '" aria-label="' + label('previousPage') +
    '">' + icon('back') + '</button><span role="status"></span>' +
    '<button type="button" class="tool" data-pdf-step="1" title="' + label('nextPage') + '" aria-label="' + label('nextPage') +
    '">' + icon('forward') + '</button></div>' : '';
  const key = JSON.stringify([path, selected.modified, selected.bytes, selected.permissions?.version, kind, state.preview]);
  const body = '<div class="viewer-surface' + (image ? ' image-viewport' : '') + '" data-state="' + (viewerGlyphs[kind] ? 'loading' : 'ready') +
    '" data-viewer-path="' + attr(path) + '">' +
    content + '</div>' + pages + details;
  return '<div class="entries viewer">' + header + pane(body, key) + strip + '</div>';
}

export function loadViewerMedia(viewer, invoke) {
  const surface = viewer?.querySelector('.viewer-surface');
  const media = surface?.querySelector('.viewer-media');
  syncImageViewport(surface, media, invoke);
  if (!media || surface.hasAttribute('data-requested')) return;
  surface.setAttribute('data-requested', '');
  const message = surface.querySelector('.viewer-message');
  const fail = () => {
    if (!surface.isConnected) return;
    surface.dataset.state = 'error';
    message.textContent = message.dataset.error;
  };
  const pages = surface.parentElement.querySelector('.pdf-page-controls');
  if (pages) {
    loadPdfPage(surface, media, pages, invoke, fail);
    return;
  }
  media.addEventListener(media.tagName === 'IMG' ? 'load' : 'loadedmetadata', () => {
    surface.dataset.state = 'ready';
    playMotion(media, 'content');
  }, { once: true });
  media.addEventListener('error', fail, { once: true });
  invoke('viewer_media', { path: surface.dataset.viewerPath }).then(url => {
    if (surface.isConnected) media.src = url;
  }).catch(fail);
}

function loadPdfPage(surface, media, controls, invoke, fail) {
  const [previous, next] = controls.querySelectorAll('button');
  const status = controls.querySelector('[role=status]');
  const format = new Intl.NumberFormat(document.documentElement.lang);
  let index = 0;
  let busy = false;

  async function show(page) {
    if (busy) return;
    busy = true;
    try {
      const result = await invoke('viewer_pdf_page', { path: surface.dataset.viewerPath, page });
      if (!surface.isConnected) return;
      media.src = result.url;
      await media.decode();
      if (!surface.isConnected) return;
      index = result.page.index;
      const count = result.page.count;
      status.textContent = format.format(index + 1) + ' / ' + format.format(count);
      const focused = document.activeElement;
      previous.disabled = index === 0;
      next.disabled = index >= count - 1;
      controls.hidden = count < 2;
      if (focused === previous && previous.disabled) next.focus({ preventScroll: true });
      if (focused === next && next.disabled) previous.focus({ preventScroll: true });
      surface.dataset.state = 'ready';
      resetImageViewport(surface);
      playMotion(media, 'content');
    } catch {
      fail();
    } finally {
      busy = false;
    }
  }

  previous.addEventListener('click', () => show(index - 1));
  next.addEventListener('click', () => show(index + 1));
  show(null);
}

export function updateViewerListing(current, markup) {
  const template = document.createElement('template');
  template.innerHTML = markup;
  const replacement = template.content.firstElementChild;
  const priorStage = current.querySelector('.viewer-stage');
  const nextStage = replacement.querySelector('.viewer-stage');
  if (priorStage.dataset.viewerKey !== nextStage.dataset.viewerKey) {
    priorStage.replaceWith(nextStage);
    if (!nextStage.querySelector('.viewer-media')) playMotion(nextStage, 'view');
  }
  const scroll = current.querySelector('.viewer-strip').scrollLeft;
  const active = document.activeElement;
  const arrow = active?.matches('[data-action="viewerStep"]') ? [...current.querySelectorAll('[data-action="viewerStep"]')].indexOf(active) : -1;
  const focusedPath = active?.closest('.viewer-strip') ? active.dataset.value : null;
  current.querySelector('.viewer-heading').replaceWith(replacement.querySelector('.viewer-heading'));
  const strip = replacement.querySelector('.viewer-strip');
  current.querySelector('.viewer-strip').replaceWith(strip);
  strip.scrollLeft = scroll;
  const selected = strip.querySelector('[aria-pressed="true"]');
  if (selected) {
    const viewport = strip.getBoundingClientRect();
    const tile = selected.getBoundingClientRect();
    if (tile.left < viewport.left) strip.scrollLeft += tile.left - viewport.left;
    else if (tile.right > viewport.right) strip.scrollLeft += tile.right - viewport.right;
  }
  if (arrow >= 0) {
    const control = current.querySelectorAll('[data-action="viewerStep"]')[arrow];
    (control.disabled ? selected : control)?.focus({ preventScroll: true });
  } else if (focusedPath) {
    (selected || [...strip.children].find(tile => tile.dataset.value === focusedPath))?.focus({ preventScroll: true });
  }
}
