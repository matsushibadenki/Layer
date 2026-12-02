export function observePreferencesSize(app, invoke, notify) {
  let scheduled = false;
  let fitting = false;
  let changed = false;

  function schedule() {
    changed = true;
    if (scheduled || fitting) return;
    scheduled = true;
    requestAnimationFrame(fit);
  }

  function contentHeight(layout, bar, width) {
    layout.style.setProperty('--preferences-fit-width', width + 'px');
    layout.dataset.fitHeight = '';
    try {
      return Math.ceil(bar.getBoundingClientRect().height + layout.getBoundingClientRect().height);
    } finally {
      delete layout.dataset.fitHeight;
      layout.style.removeProperty('--preferences-fit-width');
    }
  }

  async function fit() {
    scheduled = false;
    changed = false;
    const layout = app.querySelector('.preferences-layout');
    const bar = app.querySelector('.window-bar');
    if (!layout || !bar || layout.querySelector('.connection-editor > :empty')) return;
    fitting = true;
    try {
      layout.dataset.fitWidth = '';
      const width = Math.ceil(layout.getBoundingClientRect().width);
      delete layout.dataset.fitWidth;
      const height = contentHeight(layout, bar, width);
      const fittedWidth = await invoke('fit_preferences_window', { width, height });
      if (!changed && layout.isConnected && Math.abs(fittedWidth - width) > 0.5) {
        const fittedHeight = contentHeight(layout, bar, fittedWidth);
        if (fittedHeight !== height) {
          await invoke('fit_preferences_window', { width, height: fittedHeight });
        }
      }
    } catch (error) {
      notify(error);
    } finally {
      fitting = false;
      if (changed) schedule();
    }
  }

  new MutationObserver(schedule).observe(app, {
    subtree: true,
    childList: true,
    characterData: true,
    attributes: true,
    attributeFilter: ['hidden']
  });
  document.fonts.addEventListener('loadingdone', schedule);
}
