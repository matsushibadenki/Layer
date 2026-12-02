import { icon } from './icons.js';

export function windowBar({ title, closeLabel, titleId, details = '', actions = '', draggable = false, directoryPath }) {
  const titleContent = directoryPath === undefined
    ? '<span class="window-bar-title"' + (titleId ? ' id="' + titleId + '"' : '') + ' dir="auto">' + title + '</span>'
    : '<button type="button" class="window-bar-title path-title" data-path-menu="window" dir="auto" title="' + directoryPath +
      '" aria-haspopup="menu" aria-expanded="false">' + title + '</button>';
  return '<header class="window-bar"' + (draggable ? ' data-tauri-drag-region="deep"' : '') + '>' +
    '<button class="window-close" type="button" data-window-close title="' + closeLabel +
    '" aria-label="' + closeLabel + '">' + icon('close') + '</button>' +
    titleContent +
    details + (actions ? '<div class="window-bar-actions">' + actions + '</div>' : '') + '</header>';
}
