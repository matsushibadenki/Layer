import { icon } from './icons.js';

export function windowBar({ title, closeLabel, titleId, details = '', actions = '', draggable = false }) {
  return '<header class="window-bar"' + (draggable ? ' data-tauri-drag-region="deep"' : '') + '>' +
    '<button class="window-close" type="button" data-window-close title="' + closeLabel +
    '" aria-label="' + closeLabel + '">' + icon('close') + '</button>' +
    '<span class="window-bar-title"' + (titleId ? ' id="' + titleId + '"' : '') + ' dir="auto">' + title + '</span>' +
    details + (actions ? '<div class="window-bar-actions">' + actions + '</div>' : '') + '</header>';
}
