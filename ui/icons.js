import { folderIcon } from './folder-icons.js';
export { folderIcon, colorLabels } from './folder-icons.js';

const paths = {
  newWindow: '<rect x="3" y="5" width="18" height="14" rx="2"/><path d="M3 9h18m-9 2v6m-3-3h6"/>',
  expand: '<path d="M3 12h18M7 8l-4 4 4 4m10-8 4 4-4 4"/>',
  space: '<path d="M4 7v10m16-10v10M8 12h8"/>',
  rail: '<rect x="3" y="3" width="18" height="18" rx="3"/><path d="M10 3v18M6 7h1m-1 5h1m-1 5h1"/>',
  plus: '<path d="M5 12h14M12 5v14"/>',
  appearance: '<circle cx="12" cy="12" r="8.5"/><path d="M12 3.5a8.5 8.5 0 0 0 0 17Z" fill="currentColor" stroke="none"/>',
  language: '<circle cx="12" cy="12" r="9"/><ellipse cx="12" cy="12" rx="4" ry="9"/><path d="M3 12h18"/>',
  more: '<g fill="currentColor" stroke="none"><circle cx="5" cy="12" r="1.7"/><circle cx="12" cy="12" r="1.7"/><circle cx="19" cy="12" r="1.7"/></g>', 
  ai: '<path d="M12 2c.8 5.6 2.4 7.2 8 8-5.6.8-7.2 2.4-8 8-.8-5.6-2.4-7.2-8-8 5.6-.8 7.2-2.4 8-8ZM19 15v6m-3-3h6"/>',
  network: '<circle cx="12" cy="12" r="9"/><ellipse cx="12" cy="12" rx="4" ry="9"/><path d="M3 12h18"/>',
  back: '<path d="m15 5-7 7 7 7"/>',
  forward: '<path d="m9 5 7 7-7 7"/>',
  chevron: '<path d="m9 5 7 7-7 7"/>',
  grid: '<path d="M4 4h6v6H4zm10 0h6v6h-6zM4 14h6v6H4zm10 0h6v6h-6z"/>',
  list: '<path d="M4 6h16M4 12h16M4 18h16"/>',
  columns: '<rect x="3" y="5" width="18" height="14" rx="2"/><path d="M9 5v14m6-14v14"/>',
  search: '<circle cx="10.5" cy="10.5" r="5.5"/><path d="m15 15 5 5"/>',
  file: '<path d="M5 3h9l5 5v13H5zM14 3v6h5M8 13h8m-8 4h6"/>',
  home: '<path d="m3 11 9-8 9 8M6 9v11h12V9m-8 11v-6h4v6"/>',
  desktop: '<rect x="3" y="4" width="18" height="13" rx="2"/><path d="M8 21h8m-4-4v4"/>',
  downloads: '<path d="M12 3v12m-4-4 4 4 4-4M4 16v4h16v-4"/>',
  pictures: '<rect x="3" y="4" width="18" height="16" rx="2"/><path d="m4 17 5-6 4 4 3-3 4 5"/><circle cx="16" cy="8" r="1"/>',
  music: '<path d="M9 17V6l11-3v11"/><ellipse cx="6" cy="17" rx="3" ry="2"/><ellipse cx="17" cy="14" rx="3" ry="2"/>',
  root: '<rect x="3" y="6" width="18" height="12" rx="3"/><path d="M3 13h18m-5 2.5h2"/>',
  inspector: '<circle cx="12" cy="12" r="9"/><path d="M12 11v6m0-10v.2"/>',
  float: '<path d="M11 4h9v9m0-9-9 9M9 4H4v16h16v-5"/>',
  dock: '<rect x="4" y="4" width="16" height="16" rx="2"/><path d="M15 4v16m-7-8h4m-2-2 2 2-2 2"/>',
  close: '<path d="m6 6 12 12M18 6 6 18"/>',
  settings: '<path d="M4 6h16M4 12h16M4 18h16"/><path d="M9 3v6m6 0v6m-5 0v6"/>',
  newFolder: '<path d="M3 6h7l2 3h9v11H3zm9 6v5m-2.5-2.5h5"/>',
  rename: '<path d="m4 16 12-12 4 4L8 20H4zm10-10 4 4"/>',
  trash: '<path d="M3 6h18M9 6V3h6v3M6 6l1 15h10l1-15m-8 4v7m4-7v7"/>',
  go: '<path d="M4 12h15m-6-6 6 6-6 6"/>',
  refresh: '<path d="M20 10a8 8 0 1 0-1 7m1-13v6h-6"/>',
  open: '<path d="M5 4h8m6 7v9H5V4m9 1h6v6m0-6-9 9"/>',
  sidebar: '<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M9 4v16"/>'
};

export function icon(name) {
  if (name === 'folder') return folderIcon();
  return '<svg aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round">' + (paths[name] || paths.file) + '</svg>';
}
