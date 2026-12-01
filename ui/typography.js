const sizes = [11, 12, 13, 14, 16, 18, 20];
const families = ['system', 'serif', 'monospace', 'notoSans', 'notoSerif'];
export { sizes, families };
export function fontWeights(family) {
  if (family === 'notoSans' || family === 'notoSerif') return [100, 200, 300, 400, 500, 600, 700, 800, 900];
  return [400, 700];
}
export function effectiveWeight(preferences) {
  const weights = fontWeights(preferences.font);
  const saved = Number(preferences.fontWeight) || 400;
  return weights.reduce((best, w) => Math.abs(w - saved) < Math.abs(best - saved) ? w : best);
}

let activeId;
let status = '';
let loadedFace;
let generation = 0;
export function fontStatus() { return status; }
function setStatus(value) {
  status = value;
  document.dispatchEvent(new Event('font-status'));
}
async function fontUrl(id) {
  const tauri = window.__TAURI__;
  if (tauri) return tauri.core.convertFileSrc(id, 'layerfont');
  const catalog = await fetch('./noto-fonts.json').then(response => response.json());
  return catalog.find(font => font.id === id).url;
}
export async function applyTypography(preferences, language, retry = false) {
  const root = document.documentElement;
  const size = Number(preferences.fontSize);
  root.style.fontSize = (sizes.includes(size) ? size : 13) + 'px';
  const family = families.includes(preferences.font) ? preferences.font : 'system';
  const weight = effectiveWeight(preferences);
  root.style.setProperty('--ui-weight', String(weight));
  root.style.setProperty('--heading-weight', String(Math.min(900, weight + 200)));
  const noto = family === 'notoSans' || family === 'notoSerif';
  const id = noto ? (family === 'notoSans' ? 'sans-' : 'serif-') + language : family;
  if (!retry && id === activeId) return;
  activeId = id;
  const revision = ++generation;
  if (loadedFace) {
    document.fonts.delete(loadedFace);
    loadedFace = undefined;
  }
  if (family === 'system' || family === 'notoSans') root.style.removeProperty('--preferred-font');
  else root.style.setProperty('--preferred-font', family === 'monospace' ? 'ui-monospace, monospace' : 'ui-serif, serif');
  if (!noto) { setStatus(''); return; }
  setStatus('fontLoading');
  try {
    const face = new FontFace('Layer-' + id, 'url("' + await fontUrl(id) + '") format("truetype")', { weight: '100 900' });
    await face.load();
    if (revision !== generation) return;
    loadedFace = face;
    document.fonts.add(face);
    root.style.setProperty('--preferred-font', '"Layer-' + id + '"');
    setStatus('fontReady');
  } catch {
    if (revision === generation) setStatus('fontFailed');
  }
}
