import { icon } from './icons.js';
import { windowBar } from './window-bar.js';

const formats = {
  mp3: 'MP3', m4a: 'M4A · AAC', wav: 'WAV · PCM', flac: 'FLAC', opus: 'Opus',
  mp4: 'MP4 · H.264', webm: 'WebM · VP9', mov: 'MOV · ProRes 422',
  jpeg: 'JPEG', png: 'PNG', tiff: 'TIFF'
};
const categories = { audio: 'viewerAudio', video: 'viewerVideo', image: 'viewerImage' };
const platforms = { linux: 'Linux', macos: 'macOS', windows: 'Windows' };
const architectures = { x86_64: 'x64', aarch64: 'ARM64' };

export function createConversion({ invoke, t, label, attr, notifyText }) {
  const root = document.createElement('div');
  root.className = 'conversion-settings';
  let state;
  let request = 0;
  let draft;
  let saving = false;
  let installing = false;
  let converting = false;
  let progress = null;
  let error = '';

  function describe(error) {
    const [key, detail] = String(error).split('\n', 2);
    return detail ? t(key) + ' ' + detail : t(key);
  }

  function paintEngine() {
    const host = root.querySelector('.conversion-engine');
    if (!host) return;
    const { engine, autoDownload, platform, arch } = state;
    const target = (platforms[platform] || platform) + ' · ' + (architectures[arch] || arch);
    const downloading = installing || progress !== null;
    const status = downloading ? 'engineDownloading' : !engine.supported ? 'engineUnsupported' :
      engine.installed ? 'engineInstalled' : 'engineNotInstalled';
    const controls = engine.downloadable ? '<div class="conversion-engine-actions"><label><input type="checkbox" name="autoDownload"' +
      (autoDownload ? ' checked' : '') + (engine.supported ? '' : ' disabled') + '> ' + label('engineAutomatic') +
      '</label><button class="ai-control" type="button" data-install' + (!engine.supported || downloading ? ' disabled' : '') +
      '>' + label(engine.installed ? 'engineVerify' : 'engineDownload') + '</button></div>' : '';
    host.innerHTML = '<div class="conversion-engine-heading"><h2>' + attr(engine.name) + (engine.version ? ' ' + attr(engine.version) : '') +
      '</h2><span>' + attr(target) + '</span></div><p class="conversion-engine-status" role="status">' +
      label(status) + '</p>' + (progress ? '<progress aria-label="' + label('engineDownloading') + '" max="' +
      progress.total + '" value="' + progress.received + '"></progress>' : '') + controls;
  }

  function options(values, selected) {
    return values.map(([value, caption]) => '<option value="' + attr(value) + '"' +
      (String(value) === String(selected ?? '') ? ' selected' : '') + '>' + attr(caption) + '</option>').join('');
  }

  function confirmRemoval(name) {
    const dialog = document.createElement('dialog');
    dialog.className = 'window-dialog';
    dialog.setAttribute('aria-labelledby', 'conversion-delete-title');
    dialog.innerHTML = windowBar({
      title: label('conversionDeletePreset'), titleId: 'conversion-delete-title', closeLabel: label('closeDialog')
    }) + '<form class="window-dialog-body" method="dialog"><p>' +
      attr(t('conversionDeleteConfirm').replace('{name}', () => name)) +
      '</p><div class="dialog-actions"><button value="cancel" autofocus>' + label('cancel') +
      '</button><button value="delete">' + label('confirm') + '</button></div></form>';
    dialog.querySelector('.window-close')?.addEventListener('click', () => dialog.close('cancel'));
    document.body.append(dialog);
    return new Promise(resolve => {
      dialog.addEventListener('close', () => {
        resolve(dialog.returnValue === 'delete');
        dialog.remove();
      }, { once: true });
      dialog.showModal();
    });
  }

  function formMarkup() {
    const current = state.formats.find(option => option.format === draft.format);
    const kind = current.kind;
    const scoped = state.formats.filter(option => option.kind === kind).map(({ format }) => [format, formats[format]]);
    const field = (key, content) => '<label><span>' + label(key) + '</span>' + content + '</label>';
    const select = (key, name, choices, value = draft[name]) => field(key,
      '<select name="' + name + '">' + options(choices, value) + '</select>');
    const check = (key, name) => '<label class="conversion-check"><input type="checkbox" name="' + name + '"' +
      (draft[name] ? ' checked' : '') + '><span>' + label(key) + '</span></label>';
    const number = (key, name, min, max, placeholder = '', step = '1') => field(key,
      '<input type="number" name="' + name + '" min="' + min + '" max="' + max + '" step="' + step +
      '" value="' + attr(draft[name]) + '" placeholder="' + attr(placeholder) + '"' + (name === 'quality' ? ' required' : '') + '>');
    const sound = kind === 'audio' || (kind === 'video' && draft.keepAudio);
    const original = t('sourceValue');
    const channels = [['', original], ['1', t('audioMono')], ['2', t('audioStereo')]];
    const rates = [8000, 12000, 16000, 24000, 48000];
    const commonRates = [8000, 11025, 12000, 16000, 22050, 24000, 32000, 44100, 48000];
    const extendedRates = [...commonRates, 88200, 96000, 176400, 192000];
    const sampleRates = ['opus', 'webm'].includes(draft.format) ? rates : draft.format === 'mp3' ? commonRates :
      ['mp4', 'm4a'].includes(draft.format) ? extendedRates.slice(0, -2) : extendedRates;
    return '<form class="conversion-form"><div class="conversion-fields">' +
      field('conversionPresetName', '<input name="name" maxlength="64" required value="' + attr(draft.name) + '">') +
      select('conversionMediaKind', 'kind', Object.entries(categories).map(([key, name]) => [key, t(name)]), kind) +
      select('conversionFormat', 'format', scoped) +
      (kind === 'video' ? check('conversionKeepAudio', 'keepAudio') : '') +
      (sound ? select('conversionSampleRate', 'sampleRate', [['', original], ...sampleRates.map(rate => [rate, new Intl.NumberFormat(document.documentElement.lang).format(rate)])]) +
        select('conversionChannels', 'channels', channels) + (current.audioBitrate ? number('conversionBitrate', 'bitrate', 16, 320, '192') : '') : '') +
      (kind !== 'audio' ? number('conversionWidth', 'width', 16, 8192, original) + number('conversionHeight', 'height', 16, 8192, original) : '') +
      (kind === 'video' ? number('conversionFps', 'fps', 1, 240, original, '.001') : '') +
      (current.quality ? number('conversionQuality', 'quality', 1, 100) : '') +
      (current.speed ? select('conversionSpeed', 'speed', ['fast', 'balanced', 'slow'].map(speed =>
        [speed, t('conversionSpeed_' + speed)])) : '') +
      check('conversionKeepMetadata', 'keepMetadata') +
      '</div><div class="conversion-form-actions"><button class="ai-control" type="button" data-cancel-preset>' +
      label('cancel') + '</button><button class="ai-control" type="submit"' + (saving ? ' disabled' : '') + '>' +
      label('save') + '</button></div></form>';
  }

  function paintPresets(focus) {
    const host = root.querySelector('.conversion-presets');
    if (!host) return;
    const selected = draft?.id ?? '';
    const choices = [['', t(draft && !draft.id ? 'conversionNewPreset' : 'conversionSelectPreset')],
      ...state.presets.map(p => [p.id, p.name])];
    host.innerHTML = '<h2 id="conversion-presets-title">' + label('conversionPresets') + '</h2>' +
      '<div class="conversion-presets-bar"><select aria-labelledby="conversion-presets-title" name="preset">' +
      options(choices, selected) + '</select><button class="tool" type="button" data-new-preset aria-label="' +
      label('conversionAddPreset') + '" title="' + label('conversionAddPreset') + '">' + icon('plus') + '</button>' +
      '<button class="tool" type="button" data-remove-preset aria-label="' + label('conversionDeletePreset') +
      '" title="' + label('conversionDeletePreset') + '"' + (selected ? '' : ' disabled') + '>' +
      icon('trash') + '</button></div>' + (draft ? formMarkup() : '');
    if (focus) host.querySelector('[name="' + focus + '"]')?.focus({ preventScroll: true });
  }

  function showError(value) {
    error = value;
    const status = root.querySelector('.conversion-error');
    if (status) {
      status.hidden = !error;
      status.textContent = error;
    }
  }

  function paint() {
    root.innerHTML = state ? '<section class="conversion-engine"></section><section class="conversion-presets"></section>' +
      '<p class="conversion-error" role="alert" hidden></p>' :
      '<p role="status">' + (error ? attr(error) : label('loading')) + '</p>';
    if (state) {
      paintEngine();
      paintPresets();
      showError(error);
    }
  }

  async function refresh() {
    const token = ++request;
    const response = await invoke('conversion_settings');
    if (token !== request) return;
    const initial = !state;
    state = response;
    if (!root.isConnected) return;
    if (initial) paint();
    else paintEngine();
  }

  function setDraft(id) {
    const preset = state.presets.find(p => p.id === id);
    draft = preset ? { ...preset } : null;
    showError('');
  }

  function updateDraft(field) {
    if (!draft || !field.name) return;
    const { name, value } = field;
    if (name === 'kind') {
      const format = state.formats.find(option => option.kind === value);
      draft.format = format.format;
      draft.sampleRate = null;
    } else if (name === 'format') {
      draft.format = value;
      draft.sampleRate = null;
    } else if (field.type === 'checkbox') {
      draft[name] = field.checked;
    } else if (name === 'name' || name === 'speed') {
      draft[name] = value;
    } else {
      draft[name] = value === '' ? null : Number(value);
    }
  }

  root.addEventListener('input', event => {
    if (event.target.closest('.conversion-form')) updateDraft(event.target);
  });
  root.addEventListener('change', async event => {
    const field = event.target;
    const { name } = field;
    if (name === 'autoDownload') {
      showError('');
      try {
        await invoke('set_conversion_auto_download', { enabled: field.checked });
        await refresh();
      } catch (error) {
        paintEngine();
        showError(describe(error));
      }
    } else if (name === 'preset') {
      setDraft(field.value);
      paintPresets('preset');
    } else if (field.closest('.conversion-form')) {
      updateDraft(field);
      if (['kind', 'format', 'keepAudio'].includes(name)) paintPresets(name);
    }
  });
  root.addEventListener('click', async event => {
    if (event.target.closest('[data-install]')) {
      if (installing) return;
      installing = true;
      showError('');
      paintEngine();
      try { await invoke('install_conversion_engine'); }
      catch (error) { showError(describe(error)); }
      finally {
        installing = false;
        try { await refresh(); } catch (error) { showError(describe(error)); }
        paintEngine();
      }
    } else if (event.target.closest('[data-new-preset]')) {
      draft = { id: '', name: '', format: 'mp3', quality: 80, speed: 'balanced', keepAudio: true, keepMetadata: true };
      showError('');
      paintPresets('name');
    } else if (event.target.closest('[data-cancel-preset]')) {
      setDraft(draft.id);
      paintPresets('preset');
    } else if (event.target.closest('[data-remove-preset]') && draft?.id) {
      const { id, name } = draft;
      if (!await confirmRemoval(name)) return;
      try {
        await invoke('delete_conversion_preset', { id });
        await refresh();
        setDraft('');
        paintPresets('preset');
      } catch (error) { showError(describe(error)); }
    }
  });
  root.addEventListener('submit', async event => {
    event.preventDefault();
    if (saving || !draft) return;
    const form = event.target;
    const submit = form.querySelector('[type=submit]');
    saving = true;
    submit.disabled = true;
    showError('');
    try {
      const id = await invoke('save_conversion_preset', { preset: draft });
      await refresh();
      setDraft(id);
      paintPresets('preset');
    } catch (error) { showError(describe(error)); }
    finally {
      saving = false;
      if (submit.isConnected) submit.disabled = false;
      const active = root.querySelector('.conversion-form [type=submit]');
      if (active) active.disabled = false;
    }
  });

  async function convert(path, presetId) {
    if (converting) throw 'conversionBusy';
    converting = true;
    notifyText(t('conversionRunning'), true);
    try {
      const name = await invoke('convert_media_file', { path, presetId });
      notifyText(t('conversionDone').replace('{name}', () => name));
    } catch (error) {
      notifyText(describe(error));
    } finally {
      converting = false;
    }
  }

  return {
    root,
    async show() {
      paint();
      try { await refresh(); } catch (error) { showError(describe(error)); paint(); }
    },
    refresh,
    convert,
    presets(kind) {
      return state?.presets.filter(preset => {
        const output = state.formats.find(option => option.format === preset.format).kind;
        return kind === output || kind === 'video' && output === 'audio';
      }) ?? [];
    },
    download(update) {
      const meter = root.querySelector('progress');
      progress = update ?? null;
      if (meter && progress) meter.value = progress.received;
      else paintEngine();
      if (converting && update) {
        const percent = new Intl.NumberFormat(document.documentElement.lang, { style: 'percent' })
          .format(update.received / update.total);
        notifyText(t('engineDownloading') + ' ' + percent, true);
      } else if (converting) {
        notifyText(t('conversionRunning'), true);
      }
    }
  };
}
