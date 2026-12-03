const fixtures = {
  '/': ['Home'],
  '/Home': ['Workspace', 'Desktop', 'Documents', 'Downloads', 'Pictures', 'Music'],
  '/Home/Workspace': ['Assets', 'Build', 'Design', 'Notes.md', 'Project Plan.pdf', 'Requirements.txt', 'Roadmap.md', '.gitignore'],
  '/Home/Workspace/Design': ['Components', 'Palette.txt'],
};
const places = ['home', 'desktop', 'documents', 'downloads', 'pictures', 'music', 'root', 'workspace'].map((label, i) => ({
  label, path: ['/Home', '/Home/Desktop', '/Home/Documents', '/Home/Downloads', '/Home/Pictures', '/Home/Music', '/', '/Home/Workspace'][i]
}));
function storedLabels() {
  try { return JSON.parse(localStorage.getItem('layer-demo-labels')) || {}; } catch { return {}; }
}
function entries(path) {
  const labels = storedLabels();
  return (fixtures[path] || []).map((name, index) => {
    const folder = !name.includes('.');
    const child = path.replace(/\/$/, '') + '/' + name;
    return { path: child, has_contents: folder ? !!fixtures[child]?.length : null, color_label: labels[child] || null, name, kind: folder ? 'folder' : 'file', hidden: name.startsWith('.'),
      permissions: {kind: 'posix', bits: folder ? 0o755 : 0o644, version: child},
      bytes: folder ? null : [24576, 1200000, 7168, 18432][index % 4],
      modified: Date.UTC(2025, 0, 14 + index % 3, 10 + index % 5, 27) / 1000 };
  });
}
const history = ['/Home/Workspace'];
let index = 0;
let selection = ['/Home/Workspace/Design'];
let mode = 'list';
let hidden = false;
let inspector = 'docked';

export async function demoInvoke(command, { action, value, targets, path: folder } = {}) {
  if (command === 'list_tree_folders') return entries(folder).filter(item => item.kind === 'folder');
  if (['viewer_media', 'viewer_pdf_page', 'viewer_thumbnail'].includes(command)) throw 'viewerUnavailable';
  const current = history[index];
  if (action === 'navigate' || action === 'open' || action === 'go') {
    if (action === 'open' && entries(current).find(item => item.path === value)?.kind !== 'folder') throw 'unsupported';
    if (!(value in fixtures) && !places.some(place => place.path === value) && !Object.keys(fixtures).flatMap(entries).some(item => item.path === value && item.kind === 'folder')) throw 'invalidPath';
    if (value !== current) history.splice(++index, history.length, value);
    selection = [];
  }
  if (action === 'back' && index > 0) { index--; selection = []; }
  if (action === 'forward' && index + 1 < history.length) { index++; selection = []; }
  if (action === 'select') selection = [value];
  if (action === 'selectMany') selection = JSON.parse(value);
  if (action === 'setLabel') {
    const { paths, color } = JSON.parse(value), saved = storedLabels();
    if (!paths.every(path => entries(current).some(item => item.path === path))) throw 'missing';
    for (const path of paths) { if (color === 'none') delete saved[path]; else saved[path] = color; }
    localStorage.setItem('layer-demo-labels', JSON.stringify(saved));
    selection = paths;
  }
  if (action === 'clear') selection = [];
  if (action === 'mode') { mode = value; if (targets) selection = targets; }
  if (action === 'hidden') hidden = !hidden;
  if (action === 'inspector') inspector = inspector === 'closed' ? 'docked' : 'closed';
  if (['float', 'mkdir', 'rename', 'trash'].includes(action)) throw 'unsupported';
  const path = history[index];
  const parts = path.split('/').filter(Boolean);
  const parent = '/' + parts.slice(0, -1).join('/');
  if (mode === 'viewer' && selection.length === 0 && [undefined, 'mode', 'open', 'navigate', 'go', 'back', 'forward'].includes(action)) {
    const entry = entries(path).find(item => item.kind === 'file' && (hidden || !item.hidden));
    if (entry) selection = [entry.path];
  }
  const selected = entries(path).find(item => selection.length === 1 && item.path === selection[0]);
  const columns = path === '/' ? [] : [{ path: parent, name: parts.at(-2) || '/', entries: entries(parent) }];
  if (selected?.kind === 'folder') columns.push({ path: selected.path, name: selected.name, entries: entries(selected.path) });
  return {
    path, media: 'local', places, entries: entries(path), selection, selected, mode, columns, inspector, hidden, trash: false,
    crumbs: [['/', '/'], ...parts.map((part, i) => ['/' + parts.slice(0, i + 1).join('/'), part])],
    preview: ({ 'Palette.txt': 'Graphite\nMint\nSilver', 'Notes.md': '# Workspace Notes\nReview the next design iteration.' })[selected?.name] ?? null,
    back: index > 0, forward: index + 1 < history.length,
  };
}
