import { icon } from './icons.js';
import { playMotion } from './motion.js';

// The popup lives outside the file list so a directory notification can redraw rows.
let active;
export function closeContextMenu(restore = false) {
  if (!active) return;
  const { menu, anchor } = active;
  active = null;
  menu.remove();
  if (anchor?.hasAttribute('aria-expanded')) anchor.setAttribute('aria-expanded', 'false');
  if (restore && anchor?.isConnected) anchor.focus({ preventScroll: true });
}

export function showContextMenu(event, items, title, anchor, notify) {
  event.preventDefault();
  closeContextMenu();
  const menu = document.createElement('div');
  menu.className = 'context-menu';
  menu.setAttribute('role', 'menu');
  document.body.append(menu);
  active = { menu, anchor };
  if (anchor.hasAttribute('aria-expanded')) anchor.setAttribute('aria-expanded', 'true');
  const rect = anchor.getBoundingClientRect();
  const x = event.clientX || rect.left, y = event.clientY || rect.bottom;
  const pages = [];
  function buttons() { return Array.from(menu.querySelectorAll('button:enabled')); }
  function page(options, caption, index = 0) {
    menu.replaceChildren();
    menu.setAttribute('aria-label', caption);
    if (pages.length) {
      const back = document.createElement('button');
      back.type = 'button';
      back.className = 'context-back';
      back.textContent = '‹  ' + caption;
      back.setAttribute('role', 'menuitem');
      back.onclick = previous;
      menu.append(back);
    }
    function append(item, parent) {
      const button = document.createElement('button');
      button.type = 'button';
      button.disabled = Boolean(item.disabled);
      button.setAttribute('role', item.checked == null ? 'menuitem' : 'menuitemcheckbox');
      button.setAttribute('aria-label', item.title);
      if (item.checked != null) button.setAttribute('aria-checked', String(item.checked));
      const mark = document.createElement('span');
      mark.className = 'context-mark';
      const location = item.current != null;
      if (item.current) button.setAttribute('aria-current', 'location');
      if (item.glyph && !location) mark.innerHTML = icon(item.glyph);
      else mark.textContent = item.checked || item.current ? '✓' : '';
      mark.setAttribute('aria-hidden', 'true');
      if (item.color) {
        button.dataset.color = item.color;
        button.title = item.title;
        button.append(mark);
      } else {
        const text = document.createElement('span');
        text.className = 'context-caption';
        text.textContent = item.title;
        text.dir = 'auto';
        button.append(mark);
        if (location) {
          const glyph = document.createElement('span');
          glyph.className = 'context-glyph';
          glyph.setAttribute('aria-hidden', 'true');
          glyph.innerHTML = icon(item.glyph);
          button.append(glyph);
        }
        button.append(text);
      }
      if (item.children) {
        button.setAttribute('aria-haspopup', 'menu');
        const chevron = document.createElement('span');
        chevron.className = 'context-chevron';
        chevron.textContent = '›';
        button.append(chevron);
        button.onclick = () => {
          pages.push([options, caption, buttons().indexOf(button)]);
          page(item.children, item.title, 1);
        };
      } else button.onclick = () => {
        closeContextMenu(true);
        Promise.resolve().then(item.run).catch(notify);
      };
      parent.append(button);
    }
    for (const item of options) {
      if (!item) {
        const line = document.createElement('hr');
        line.setAttribute('role', 'separator');
        menu.append(line);
      } else if (item.colors) {
        const group = document.createElement('div');
        group.className = 'context-colors';
        for (const color of item.colors) append(color, group);
        menu.append(group);
      } else append(item, menu);
    }
    menu.style.left = Math.max(4, Math.min(x, innerWidth - menu.offsetWidth - 4)) + 'px';
    menu.style.top = Math.max(4, Math.min(y, innerHeight - menu.offsetHeight - 4)) + 'px';
    buttons()[index]?.focus({ preventScroll: true });
    playMotion(menu, 'popup');
  }
  function previous() { if (pages.length) page(...pages.pop()); }
  menu.onkeydown = e => {
    e.stopPropagation();
    const options = buttons(), index = options.indexOf(document.activeElement);
    if (e.key === 'Escape') { e.preventDefault(); closeContextMenu(true); }
    else if (e.key === 'Tab') closeContextMenu();
    else if (e.key === 'ArrowLeft') { e.preventDefault(); previous(); }
    else if (e.key === 'ArrowRight' && options[index]?.hasAttribute('aria-haspopup')) {
      e.preventDefault(); options[index].click();
    } else if (['ArrowDown','ArrowUp','Home','End'].includes(e.key)) {
      e.preventDefault();
      const next = { ArrowDown: index + 1, ArrowUp: index - 1, Home: 0, End: options.length - 1 }[e.key];
      options[(next + options.length) % options.length]?.focus();
    }
  };
  page(items, title);
}
function dismissOutside(event) {
  if (active && !active.menu.contains(event.target)) closeContextMenu();
}
document.addEventListener('pointerdown', dismissOutside, true);
document.addEventListener('mousedown', dismissOutside, true);
// WebKitGTK can synthesize a primary click on release of the secondary button.
// A real outside press has already dismissed the menu in dismissOutside.
document.addEventListener('click', event => {
  if (active && !active.menu.contains(event.target)) {
    event.preventDefault();
    event.stopImmediatePropagation();
  }
}, true);
window.addEventListener('resize', () => closeContextMenu());
window.addEventListener('blur', () => closeContextMenu());
