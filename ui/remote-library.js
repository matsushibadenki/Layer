import { windowBar } from './window-bar.js';

export function remoteLibrary(invoke, t, onError) {
  const queue = document.createElement('dialog');
  queue.id = 'remote-queue';
  queue.className = 'window-dialog';
  queue.setAttribute('aria-labelledby', 'remote-queue-title');
  const editor = document.createElement('dialog');
  editor.className = 'window-dialog';
  editor.setAttribute('aria-labelledby', 'remote-bookmark-title');
  document.body.append(queue, editor);

  let timer;
  let reading = false;
  let snapshot = '';
  const rowStates = new Set(['queued', 'failed', 'interrupted']);
  const progressNumber = value => new Intl.NumberFormat(document.documentElement.lang, { maximumFractionDigits: 1 }).format(value);
  const element = (tag, content, className) => {
    const item = document.createElement(tag);
    if (className) item.className = className;
    if (content) item.textContent = content;
    return item;
  };

  async function refresh() {
    if (!queue.open || reading) return;
    reading = true;
    try {
      const jobs = await invoke('remote_jobs');
      if (!queue.open) return;
      const next = JSON.stringify(jobs);
      if (snapshot === next) return;
      snapshot = next;
      const list = queue.querySelector('.remote-jobs');
      const focus = document.activeElement?.dataset.resumeJob;
      list.replaceChildren();
      for (const job of jobs) {
        const row = element('li', null, 'remote-job');
        const info = element('div');
        const title = element('strong', job.name);
        title.title = job.local;
        const status = element('small', [t(job.upload ? 'remoteQueueUpload' : 'remoteQueueDownload'),
          job.server, t('remoteQueueState_' + job.state)].join(' · '));
        status.title = job.remote;
        info.append(title, status);
        if (job.total > 0 && job.state !== 'completed') {
          const meter = element('progress');
          meter.max = job.totalBytes || job.total;
          meter.value = job.totalBytes ? Math.min(job.totalBytes, job.bytes + job.currentBytes) : job.completed;
          meter.setAttribute('aria-label', t('remoteTransferProgress'));
          const count = element('small', progressNumber(job.completed) + ' / ' + progressNumber(job.total));
          const progress = element('div', null, 'remote-job-progress');
          progress.append(meter, count);
          info.append(progress);
        }
        if (job.detail) info.append(element('small', t(job.detail), 'remote-job-error'));
        row.append(info);
        if (rowStates.has(job.state)) {
          const resume = element('button', t(job.state === 'failed' ? 'retry' : 'remoteQueueResume'), 'ai-control');
          resume.type = 'button';
          resume.dataset.resumeJob = job.id;
          resume.disabled = !job.canResume;
          resume.title = t(job.canResume ? 'remoteQueueResume' : 'remoteQueueMatchingServer');
          row.append(resume);
          if (job.id === focus && !resume.disabled) requestAnimationFrame(() => resume.focus({ preventScroll: true }));
        }
        list.append(row);
      }
      if (!jobs.length) list.append(element('li', t('remoteQueueEmpty')));
      queue.querySelector('.remote-queue-hint').hidden = !jobs.some(job => rowStates.has(job.state) && !job.canResume);
    } finally { reading = false; }
  }

  queue.addEventListener('close', () => clearInterval(timer));
  queue.addEventListener('click', async event => {
    const button = event.target.closest('[data-resume-job]');
    if (!button || button.disabled) return;
    button.disabled = true;
    try {
      await invoke('remote_resume_job', { id: button.dataset.resumeJob });
      snapshot = '';
      await refresh();
    } catch (error) {
      queue.querySelector('.remote-queue-error').textContent = t(String(error));
      if (button.isConnected) button.disabled = false;
    }
  });

  const update = () => refresh().catch(error => {
    if (queue.open) queue.querySelector('.remote-queue-error').textContent = t(String(error));
  });

  function open() {
    if (queue.open) return;
    snapshot = '';
    queue.innerHTML = windowBar({ title: t('remoteQueue'), titleId: 'remote-queue-title', closeLabel: t('close') }) +
      '<div class="window-dialog-body"><p class="remote-queue-error" role="status"></p>' +
      '<p class="remote-queue-hint" hidden></p><ul class="remote-jobs"></ul></div>';
    queue.querySelector('.remote-queue-hint').textContent = t('remoteQueueMatchingServer');
    queue.showModal();
    update();
    timer = setInterval(update, 800);
  }

  function editBookmark(bookmark, remove = false) {
    if (editor.open) return;
    const title = t(remove ? 'remoteBookmarkRemove' : 'rename');
    editor.innerHTML = windowBar({ title, titleId: 'remote-bookmark-title', closeLabel: t('close') }) +
      '<div class="window-dialog-body"><form class="remote-bookmark-edit"><label><span></span><input name="name" maxlength="120" required></label>' +
      '<div class="dialog-actions"><button type="button" data-window-close></button><button type="submit"></button></div></form></div>';
    const form = editor.querySelector('form');
    const input = form.elements.name;
    form.querySelector('span').textContent = remove ? bookmark.name : t('name');
    form.querySelector('[data-window-close]').textContent = t('cancel');
    const submit = form.querySelector('[type=submit]');
    submit.textContent = t(remove ? 'remoteBookmarkRemove' : 'save');
    input.value = bookmark.name;
    input.hidden = remove;
    form.addEventListener('submit', async event => {
      event.preventDefault();
      submit.disabled = true;
      try {
        await invoke('remote_bookmark_edit', { id: bookmark.id, name: remove ? null : input.value });
        editor.close();
      } catch (error) {
        editor.close();
        onError(error);
      }
    });
    editor.showModal();
    if (!remove) input.select();
  }
  return { open, editBookmark, update };
}
