import { animate } from './vendor/anime-5.0.0.mjs';

const reducedMotion = matchMedia('(prefers-reduced-motion: reduce)');
const active = new Map();
export const motionSpeeds = [0.5, 0.75, 1, 1.25, 1.5, 2];
let enabled = true;
let playbackRate = 1;

export function effectiveMotionSpeed(value) {
  const speed = Number(value);
  return motionSpeeds.includes(speed) ? speed : 1;
}

export function configureMotion(animateInterface, speed) {
  enabled = animateInterface;
  const rate = effectiveMotionSpeed(speed);
  if (!enabled) resetMotion();
  else if (rate !== playbackRate) {
    for (const animation of active.values()) animation.speed = rate;
  }
  playbackRate = rate;
}

const effects = {
  window: { opacity: [.72, 1], duration: 190 },
  view: { opacity: [.62, 1], duration: 160 },
  settle: { opacity: [.88, 1], duration: 135 },
  content: { opacity: [.52, 1], duration: 145 },
  fromLeft: { opacity: [.62, 1], x: [-7, 0], duration: 180 },
  fromRight: { opacity: [.62, 1], x: [7, 0], duration: 180 },
  fromTop: { opacity: [.6, 1], y: [-5, 0], duration: 155 },
  fromBottom: { opacity: [.6, 1], y: [5, 0], duration: 155 },
  popup: { opacity: [.46, 1], y: [-4, 0], duration: 135 },
  dialog: { opacity: [.55, 1], y: [6, 0], scale: [.985, 1], duration: 185 },
  press: { scale: [.92, 1], duration: 135 },
  pressText: { opacity: [.7, 1], duration: 135 }
};

export function playMotion(element, effect) {
  if (!element?.isConnected || !enabled || reducedMotion.matches) return;
  active.get(element)?.revert();
  const animation = animate(element, {
    ...effects[effect],
    ease: 'outCubic',
    playbackRate,
    onComplete: completed => {
      if (active.get(element) !== completed) return;
      active.delete(element);
      completed.revert();
    }
  });
  active.set(element, animation);
}

function resetMotion() {
  for (const animation of active.values()) animation.revert();
  active.clear();
}

export function observeInterfaceMotion() {
  reducedMotion.addEventListener('change', () => { if (reducedMotion.matches) resetMotion(); });
  window.addEventListener('pagehide', resetMotion);

  const press = event => {
    const button = event.target.closest?.('button:not(:disabled, .entry, [draggable=true])');
    if (!button) return;
    const glyph = button.querySelector(':scope > svg:only-child');
    playMotion(glyph ?? button, glyph ? 'press' : 'pressText');
  };
  document.addEventListener('pointerdown', event => {
    if (event.isPrimary && event.button === 0) press(event);
  }, { passive: true });
  document.addEventListener('click', event => { if (!event.detail) press(event); });

  new MutationObserver(records => {
    for (const { target } of records) {
      if (target instanceof HTMLDialogElement && target.open) playMotion(target, 'dialog');
    }
  }).observe(document.body, { subtree: true, attributes: true, attributeFilter: ['open'] });
}

const panels = [
  ['.launcher-rail', 'fromLeft'],
  ['.workspace > .sidebar', 'fromLeft'],
  ['.folder-tree', 'fromLeft'],
  ['.workspace > .inspector', 'fromRight'],
  ['.file-tabs', 'fromTop'],
  ['.crumbs', 'fromBottom']
];

// Update after navigation or layout actions. Directory watch updates keep the
// current presentation so frequent background notifications do not replay it.
export function trackWorkspaceMotion(root) {
  let route;
  let visible = new Set();
  return nextRoute => {
    const prior = visible;
    visible = new Set();
    let layoutChanged = false;
    for (const [selector, effect] of panels) {
      const panel = root.querySelector(selector);
      const shown = Boolean(panel?.getClientRects().length);
      if (shown) visible.add(selector);
      if (shown === prior.has(selector)) continue;
      layoutChanged = true;
      if (route !== undefined && shown) playMotion(panel, effect);
    }
    if (route === undefined) playMotion(root.querySelector('.file-window'), 'window');
    else if (nextRoute !== route || layoutChanged) {
      playMotion(root.querySelector('.entries'), nextRoute === route ? 'settle' : 'view');
    }
    route = nextRoute;
  };
}
