const rowSelector = '.sidebar [data-order-group]';

export function installSidebarOrder(app, move, notify) {
  let gesture;
  let target;
  let suppressClick = false;

  function clearTarget() {
    if (target) delete target.dataset.orderDrop;
    target = undefined;
  }
  function reset() {
    clearTarget();
    gesture?.row.removeAttribute('data-order-dragging');
    gesture = undefined;
  }
  app.addEventListener('pointerdown', event => {
    if (event.button !== 0 || !event.isPrimary) return;
    suppressClick = false;
    reset();
    const row = event.target.closest(rowSelector);
    if (row && !event.ctrlKey) gesture = { row, id: event.pointerId, x: event.clientX, y: event.clientY };
  });
  app.addEventListener('pointermove', event => {
    if (!gesture || event.pointerId !== gesture.id) return;
    const { row, x, y } = gesture;
    if (!row.isConnected) { reset(); return; }
    if (!gesture.dragging) {
      if (Math.hypot(event.clientX - x, event.clientY - y) < 6) return;
      gesture.dragging = true;
      row.dataset.orderDragging = '';
      row.setPointerCapture(event.pointerId);
    }

    const over = document.elementFromPoint(event.clientX, event.clientY)?.closest(rowSelector);
    if (target !== over) clearTarget();
    if (!over || over === row || over.dataset.orderGroup !== row.dataset.orderGroup) return;
    target = over;
    const rect = over.getBoundingClientRect();
    over.dataset.orderDrop = event.clientY >= rect.top + rect.height / 2 ? 'after' : 'before';
  });
  app.addEventListener('pointerup', event => {
    if (!gesture || event.pointerId !== gesture.id) return;
    const { row, dragging } = gesture;
    const destination = target;
    const after = destination?.dataset.orderDrop === 'after';
    reset();
    if (!dragging) return;
    suppressClick = true;
    if (destination?.isConnected && row.isConnected) {
      move(row.dataset.orderGroup, row.dataset.orderId, destination.dataset.orderId, after).catch(notify);
    }
  });
  app.addEventListener('pointercancel', reset);
  window.addEventListener('blur', reset);
  app.addEventListener('click', event => {
    if (!suppressClick || !event.detail) return;
    suppressClick = false;
    event.preventDefault();
    event.stopImmediatePropagation();
  }, true);
}
