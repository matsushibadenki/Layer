import { icon, folderIcon } from './icons.js';
import { playMotion } from './motion.js';

export function createLauncher({ invoke, demo, label, attr, render, navigate }) {
  let state = { visible: true, items: [], home: '/Home' };
  let menu = false;
  let editing = false;
  const demoKey = 'layer-demo-launcher';
  async function load() {
    if (!demo) state = await invoke('launcher_state');
    else {
      try { state = JSON.parse(localStorage.getItem(demoKey)) || state; } catch {}
    }
  }

  function bar(path) {
    if (!state.visible) return '';
    const menuAction = name => '<button class="settings-action" data-rail="' + name + '">' + label(name) + '</button>';
    const items = state.items.map(item => {
      const title = (editing ? label('unpin') + ' · ' : '') + attr(item.name);
      const graphic = item.application ? '<span class="app-monogram">' + attr(Array.from(item.name).slice(0, 2).join('')) + '</span>' : folderIcon(item);
      return '<button type="button" class="pin" data-rail="' + (editing ? 'unpin' : 'openPin') + '" data-pin="' + attr(item.id) +
        '" title="' + title + ' — ' + attr(item.path) + '" aria-label="' + title + '"' +
        (!editing && !item.application && item.path === path ? ' aria-current="location"' : '') + '>' + graphic +
        (editing ? '<span class="unpin-mark" aria-hidden="true">−</span>' : '') + '</button>';
    }).join('');
    return '<nav class="launcher-rail" aria-label="' + label('launcher') + '"><button type="button" class="tool pin-home" data-rail="home" title="' + label('home') + '" aria-label="' + label('home') + '">' + icon('home') + '</button>' +
      '<div class="pinned-items">' + items + '</div><button type="button" class="pin-add" data-rail="pinMenu" aria-expanded="' + menu +
      '" title="' + label('pinMenu') + '" aria-label="' + label('pinMenu') + '">' + icon('plus') + '</button>' +
      (menu ? '<div class="rail-menu">' + menuAction('pinCurrent') + (demo ? '' : menuAction('pinFolder') + menuAction('pinApp')) +
        (items ? menuAction('editPins') : '') + '</div>' : '') +
      '</nav>';
  }

  async function handle(name, id, path) {
    if (name === 'pinMenu') menu = !menu;
    else {
      menu = false;
      const item = state.items.find(item => item.id === id);
      if (name === 'home') {
        await load();
        await navigate(state.home || '/Home');
      }
      if (name === 'editPins') editing = !editing;
      if (name === 'toggleRail' || name === 'unpin') {
        const visible = name === 'toggleRail' ? !state.visible : null;
        const remove = name === 'unpin' ? id : null;
        if (demo) {
          state.visible = visible ?? state.visible;
          state.items = state.items.filter(item => item.id !== remove);
        } else state = await invoke('edit_launcher', { visible, remove });
        if (!state.items.length || !state.visible) editing = false;
      }
      if (['pinCurrent', 'pinFolder', 'pinApp'].includes(name)) {
        if (demo) {
          if (!state.items.some(item => item.path === path)) state.items.push({ id: path, path, name: path.split('/').at(-1) || '/', application: false });
        } else state = await invoke('add_shortcut', { kind: { pinCurrent: 'current', pinFolder: 'folder', pinApp: 'application' }[name], current: path });
        editing = false;
      }
      if (name === 'openPin' && item) {
        if (item.application) await invoke('launch_shortcut', { id });
        else await navigate(item.path);
      }
      if (demo) try { localStorage.setItem(demoKey, JSON.stringify(state)); } catch {}
    }
    render();
    if (name === 'pinMenu' && menu) playMotion(document.querySelector('.rail-menu'), 'popup');
  }
  function dismiss() {
    if (!menu) return;
    menu = false;
    document.querySelector('.rail-menu')?.remove();
    document.querySelector('.pin-add')?.setAttribute('aria-expanded', 'false');
  }
  async function setHome(path, choose = false) {
    if (demo) {
      state.home = path || '/Home';
      localStorage.setItem(demoKey, JSON.stringify(state));
    } else state = await invoke('set_launcher_home', { path, choose });
    render();
  }
  function affectsPins(folders) {
    return state.items.some(item => {
      if (item.application) return false;
      const parent = item.path.slice(0, Math.max(item.path.lastIndexOf('/'), item.path.lastIndexOf('\\')) + 1);
      return folders.some(folder => item.path === folder || parent === folder || parent === folder + '/' || parent === folder + '\\');
    });
  }
  return { load, affectsPins, bar, handle, dismiss, setHome, home: () => state.home, layout: () => state.layout, toolbar: () => state.toolbar, sidebarOrder: () => state.sidebar_order || {}, collapsedGroups: () => state.sidebar_collapsed, visible: () => state.visible };
}
