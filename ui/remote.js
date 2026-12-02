import { icon } from './icons.js';
import { windowBar } from './window-bar.js';

const words = {
  en: ['Connect to Server', 'Protocol', 'Server', 'Port', 'Username', 'Password or key passphrase', 'Initial folder', 'SSH host fingerprint', 'Read fingerprint', 'Verify the fingerprint with your server administrator before connecting.', 'Private key path (optional)', 'Share', 'Domain (optional)', 'Guest / anonymous', 'Allow unencrypted FTP', 'Connect', 'Disconnect', 'Parent folder', 'Connection timed out.', 'Enter a hostname or IP address and a valid port.', 'FTP sends credentials without encryption. Explicit permission is required.', 'Enter a verified SSH host fingerprint.', 'The server is disconnected.', 'Close', 'Refresh', 'No items', 'Name', 'Size', 'Working…'],
  ja: ['サーバーへ接続', 'プロトコル', 'サーバー', 'ポート', 'ユーザー名', 'パスワード／鍵のパスフレーズ', '開始フォルダ', 'SSH ホスト鍵の指紋', '指紋を取得', '接続前にサーバー管理者から得た指紋と照合してください。', '秘密鍵のパス（任意）', '共有名', 'ドメイン（任意）', 'ゲスト／匿名', '暗号化なしの FTP を許可', '接続', '切断', '親フォルダ', '接続がタイムアウトしました。', 'ホスト名または IP アドレスと有効なポートを入力してください。', 'FTP の認証情報は暗号化されません。許可を選択してください。', '照合済みの SSH ホスト鍵の指紋を入力してください。', 'サーバーは切断されています。', '閉じる', '再読み込み', '項目がありません', '名前', 'サイズ', '処理中…'],
  'zh-CN': ['连接服务器', '协议', '服务器', '端口', '用户名', '密码或密钥口令', '起始文件夹', 'SSH 主机指纹', '读取指纹', '连接前请向服务器管理员核对指纹。', '私钥路径（可选）', '共享名', '域（可选）', '来宾／匿名', '允许未加密的 FTP', '连接', '断开连接', '上级文件夹', '连接超时。', '请输入主机名或 IP 地址以及有效端口。', 'FTP 会以明文发送凭据，必须明确允许。', '请输入已核对的 SSH 主机指纹。', '服务器已断开连接。', '关闭', '刷新', '没有项目', '名称', '大小', '正在处理…']
};
const ports = { sftp: 22, cloudFtp: 22, ftp: 21, ftps: 21, webdav: 443, smb: 445 };
const protocols = {
  sftp: 'SFTP',
  cloudFtp: 'Google Cloud FTP (SFTP)',
  ftp: 'FTP',
  ftps: 'Explicit FTPS',
  webdav: 'WebDAV (HTTPS)',
  s3: 'Amazon S3 / S3-compatible',
  smb: 'Samba / SMB 2/3',
  googleDrive: 'Google Drive'
};
const isSsh = protocol => protocol === 'sftp' || protocol === 'cloudFtp';
const formKind = protocol => Object.hasOwn(ports, protocol) ? 'network' : protocol;
const networkFields = ['host', 'port', 'username', 'startPath', 'fingerprint', 'share', 'domain', 'keyPath', 'guest', 'allowPlain'];
const s3Fields = ['bucket', 'region', 'endpoint', 'startPath', 'forcePathStyle'];
const driveRoots = { 'my-drive': 'googleMyDrive', 'shared-with-me': 'googleSharedWithMe', 'shared-drives': 'googleSharedDrives' };
const errors = { remoteTimeout: 18, remoteInvalidHost: 19, remotePlain: 20, remoteFingerprintRequired: 21, remoteDisconnected: 22 };

export function remoteLabel(locale) {
  return words[locale][0];
}

export function remoteBrowser(invoke, locale, translate, dialog, configure, openSettings, openQueue) {
  let view;
  let google = {};
  let protocolChoice;
  const drafts = {};
  let allowDriveUpload = false;
  let bookmark;
  let refreshPending = false;
  const t = index => words[locale()][index];
  const get = selector => dialog.querySelector(selector);
  const feedback = error => { get('.remote-error').textContent = error ? (errors[error] === undefined ? translate(String(error)) : t(errors[error])) : ''; };
  function field(label, name, type = 'text', attributes = '') {
    return '<label><span>' + (typeof label === 'number' ? t(label) : translate(label)) + '</span><input name="' + name + '" type="' + type + '" ' + attributes + '></label>';
  }
  function control(index, name, glyph) {
    return '<button type="button" class="tool" data-remote="' + name + '" aria-label="' + t(index) + '" title="' + t(index) + '">' + icon(glyph) + '</button>';
  }
  function actionButton(key, action, glyph) {
    return '<button type="button" class="tool" data-remote="' + action + '" title="' + translate(key) + '" aria-label="' + translate(key) + '">' + icon(glyph) + '</button>';
  }
  function readProfile() {
    try { return JSON.parse(localStorage.getItem('layer-server-profile')) || {}; } catch { return {}; }
  }
  function saveProfile(value) {
    try { localStorage.setItem('layer-server-profile', JSON.stringify(value)); } catch {}
  }
  function profileValues(form, names) {
    return Object.fromEntries(names.map(name => {
      const input = form.elements[name];
      return [name, input.type === 'checkbox' ? input.checked : input.value];
    }));
  }
  function s3Form() {
    return field('remoteS3Bucket', 'bucket', 'text', 'required spellcheck="false"') +
      field('remoteS3Region', 'region', 'text', 'required spellcheck="false" value="us-east-1"') +
      field('remoteS3AccessKey', 'accessKeyId', 'text', 'required spellcheck="false"') +
      field('remoteS3SecretKey', 'secretAccessKey', 'password', 'required') +
      field('remoteS3EndpointField', 'endpoint', 'url', 'spellcheck="false" placeholder="https://"') +
      field('remoteS3Token', 'sessionToken', 'password') +
      field('remoteS3Prefix', 'startPath', 'text', 'value="/" spellcheck="false"') +
      '<label class="remote-check"><input name="forcePathStyle" type="checkbox">' + translate('remoteS3PathStyle') + '</label>' +
      '<button type="submit">' + t(15) + '</button>';
  }
  function googleFields() {
    const button = (action, key, enabled) => '<button class="ai-control" type="button" data-remote="' + action +
      '"' + (enabled ? '' : ' disabled') + '>' + translate(key) + '</button>';
    const permission = google.authorized
      ? '<small>' + translate(google.write_access ? 'remoteDriveWrite' : 'remoteDriveReadOnly') + '</small>'
      : '<label class="remote-check" title="' + translate('remoteDriveUploadScope') + '"><input name="allowDriveUpload" type="checkbox"' +
        (allowDriveUpload ? ' checked' : '') + (google.configured ? '' : ' disabled') + '>' + translate('remoteDriveAllowUpload') + '</label>';
    return '<div class="google-settings"><p class="google-account" role="status"></p>' + permission + '<div class="google-actions">' +
      button('googleImport', 'googleImport', true) +
      (google.authorized ? button('googleSignOut', 'googleSignOut', true) : button('googleAuthorize', 'googleAuthorize', google.configured)) +
      '</div><button class="ai-control" type="submit"' + (google.authorized ? '' : ' disabled') + '>' + t(15) + '</button></div>';
  }
  function render() {
    const saved = bookmark?.profile ?? readProfile();
    protocolChoice ||= Object.hasOwn(protocols, saved.protocol) ? saved.protocol : 'sftp';
    const kind = formKind(protocolChoice);
    dialog.innerHTML = (configure ? '' : windowBar({ title: t(0), titleId: 'remote-title', closeLabel: t(23) }) +
      '<div class="window-dialog-body">') +
      '<p class="remote-error" role="status"></p>' +
      (view ? '<div class="remote-location">' + (configure ? '' : control(17, 'up', 'back') + control(24, 'refresh', 'refresh')) +
        '<strong></strong>' + (configure ? '' :
          (view.can_upload ? actionButton('remoteUpload', 'upload', 'upload') + actionButton('remoteUploadFolder', 'uploadFolder', 'uploadFolder') : '') +
          actionButton('remoteBookmarkAdd', 'bookmark', 'bookmark') + actionButton('remoteQueue', 'queue', 'transferQueue')) +
        '<button type="button" data-remote="disconnect">' + t(16) + '</button>' +
        (configure && view.google_path ? '<button type="button" data-remote="googleSignOut">' + translate('googleSignOut') + '</button>' : '') + '</div>' +
        (configure ? '' : '<form class="remote-bookmark-form" hidden><label>' + translate('name') +
          '<input name="bookmarkName" maxlength="120" required></label><button type="submit">' + translate('save') +
          '</button></form><div class="remote-list"><div class="remote-columns"><span>' + t(26) +
          '</span><span>' + t(27) + '</span></div><div class="remote-results"></div></div>') : !configure ?
        '<button type="button" class="ai-control" data-remote="settings">' + translate('settings') + '</button>' :
        '<form class="remote-form" autocomplete="off"><label>' + t(1) + '<select name="protocol">' +
        Object.entries(protocols).map(([value, name]) => '<option value="' + value + '">' + name + '</option>').join('') +
        '</select></label>' + (kind === 'googleDrive' ? googleFields() : kind === 's3' ? s3Form() : field(2, 'host', 'text', 'required spellcheck="false" placeholder="server.example"') +
        field(3, 'port', 'number', 'min="1" max="65535" required value="' + ports[protocolChoice] + '"') +
        field(4, 'username') + field(5, 'password', 'password') +
        field(6, 'startPath', 'text', 'required value="/" spellcheck="false"') +
        '<div class="remote-auth" data-protocols="sftp cloudFtp">' + field(7, 'fingerprint', 'text', 'spellcheck="false"') +
        '<button type="button" data-remote="probe">' + t(8) + '</button><code class="remote-fingerprint" hidden></code><small>' + t(9) + '</small>' + field(10, 'keyPath', 'text', 'spellcheck="false"') +
        '<button type="button" data-remote="chooseKey">' + translate('remoteChooseKey') + '</button>' +
        '<button class="remote-keys-toggle" type="button" data-remote="keys" aria-expanded="false">' + translate('remoteSshKeys') + '</button>' +
        '<section class="remote-keys" hidden aria-label="' + translate('remoteSshKeys') + '"></section></div>' +
        '<div class="remote-auth" data-protocols="smb">' + field(11, 'share') + field(12, 'domain') + '</div>' +
        '<label class="remote-check" data-protocols="ftp ftps smb"><input name="guest" type="checkbox">' + t(13) + '</label>' +
        '<label class="remote-check" data-protocols="ftp"><input name="allowPlain" type="checkbox">' + t(14) + '</label>' +
        '<button type="submit">' + t(15) + '</button>') + '</form>') + (configure ? '' : '</div>');
    if (view) {
      const names = view.google_path;
      const displayPath = names ? '/' + names.map((name, index) => index === 0 && driveRoots[name] ? translate(driveRoots[name]) : name).join(' / ') : view.path;
      const location = get('.remote-location strong');
      location.textContent = view.server + '  ' + displayPath;
      location.title = location.textContent;
      if (configure) return;
      get('[data-remote=up]').disabled = view.path === '/';
      const results = get('.remote-results');
      for (const item of view.entries) {
        const component = item.path_component ?? item.name;
        const folder = item.file_type === 'Directory';
        const browsable = folder && !/[\\/\0\r\n]/.test(component) && !['.', '..'].includes(component);
        const openGoogle = Boolean(view.google_path) && item.file_type === 'File' && item.path_component;
        const row = document.createElement('div');
        row.className = 'remote-entry';
        const primary = document.createElement(browsable || openGoogle ? 'button' : 'span');
        primary.className = 'item-name remote-item';
        primary.innerHTML = icon(folder ? 'folder' : 'file') + '<span></span>';
        const root = view.google_path && view.path === '/' && driveRoots[component];
        const name = root ? translate(root) : item.name;
        primary.lastElementChild.textContent = name;
        primary.title = openGoogle ? name + ' · ' + translate('googleOpen') : name;
        if (openGoogle) {
          primary.type = 'button';
          primary.dataset.googleOpen = component;
        }
        if (browsable) {
          primary.type = 'button';
          primary.dataset.remotePath = (view.path === '/' ? '' : view.path) + '/' + component;
        }
        const size = document.createElement('span');
        size.textContent = folder || (openGoogle && item.size === 0) ? '—' : new Intl.NumberFormat(locale()).format(item.size) + ' B';
        row.append(primary, size);
        const downloadable = item.file_type === 'File' || (browsable && !(view.google_path && view.path === '/'));
        if (downloadable && !/[\\/\0\r\n]/.test(component) && !['.', '..'].includes(component)) {
          const key = folder ? 'remoteDownloadFolder' : 'remoteDownload';
          row.insertAdjacentHTML('beforeend', actionButton(key, folder ? 'downloadFolder' : 'download', 'downloads'));
          const download = row.lastElementChild;
          download.dataset.component = component;
          download.setAttribute('aria-label', translate(key) + ' ' + name);
        }
        results.append(row);
      }
      if (!view.entries.length) results.textContent = t(25);
    } else if (configure) {
      const form = get('form');
      form.elements.protocol.value = protocolChoice;
      if (kind === 'googleDrive') {
        get('.google-account').textContent = google.email || translate(google.authorized ? 'googleSignedIn' : google.configured ? 'googleCredentialsReady' : 'googleCredentialsNeeded');
      } else {
        const values = bookmark ? saved : kind === 's3' ? drafts.s3 || saved.s3 || {} : drafts.network || saved;
        const sameNetwork = (values.networkProtocol || values.protocol) === protocolChoice;
        for (const key of kind === 's3' ? s3Fields : networkFields) {
          if (kind === 'network' && !sameNetwork && ['port', 'fingerprint'].includes(key)) continue;
          const input = form.elements[key];
          if (input.type === 'checkbox') input.checked = values[key] === true;
          else if (typeof values[key] === 'string' || typeof values[key] === 'number') input.value = values[key];
        }
        if (kind === 'network') updateProtocol(false);
      }
    }
  }
  function updateProtocol(resetPort) {
    const form = get('form');
    const protocol = form.elements.protocol.value;
    if (resetPort) {
      form.elements.port.value = ports[protocol];
      form.elements.password.value = '';
      form.elements.fingerprint.value = '';
      get('.remote-fingerprint').hidden = true;
      form.elements.allowPlain.checked = false;
    }
    for (const group of form.querySelectorAll('[data-protocols]')) {
      group.hidden = !group.dataset.protocols.split(' ').includes(protocol);
    }
    const cloud = protocol === 'cloudFtp';
    form.elements.fingerprint.required = isSsh(protocol);
    form.elements.keyPath.required = cloud;
    form.elements.username.required = cloud;
    form.elements.keyPath.previousElementSibling.textContent = cloud ? translate('remoteCloudKey') : t(10);
    form.elements.password.previousElementSibling.textContent = cloud ? translate('remoteCloudPassphrase') : t(5);
    form.elements.share.required = protocol === 'smb';
  }
  async function request(command, args, onSuccess, working = t(28)) {
    dialog.setAttribute('aria-busy', 'true');
    const controls = [...dialog.querySelectorAll('button, input, select')].filter(el => !el.disabled);
    controls.forEach(el => { el.disabled = true; });
    get('.remote-error').textContent = working;
    try {
      const result = await invoke(command, args);
      feedback();
      await onSuccess(result);
    }
    catch (error) { feedback(error); }
    finally {
      controls.forEach(el => { el.disabled = false; });
      dialog.removeAttribute('aria-busy');
      if (refreshPending) {
        refreshPending = false;
        if (dialog.open) sync().catch(feedback);
      }
    }
  }
  const browse = path => request('browse_remote', { path, sessionId: view.session_id }, result => { view = result; render(); });
  function loadKeys() {
    request('ssh_keys_list', {}, keys => {
      const panel = get('.remote-keys');
      panel.replaceChildren();
      const refresh = document.createElement('button');
      refresh.type = 'button';
      refresh.dataset.remote = 'refreshKeys';
      refresh.textContent = t(24);
      panel.append(refresh);
      if (!keys.length) {
        const message = document.createElement('p');
        message.textContent = translate('remoteSshKeysEmpty');
        panel.append(message);
      }
      for (const key of keys) {
        const row = document.createElement('div');
        row.className = 'remote-key';
        const description = document.createElement('div');
        const name = document.createElement('strong');
        name.textContent = key.name;
        name.title = key.path;
        const kind = document.createElement('small');
        kind.textContent = translate(key.isPublic ? 'remoteSshPublic' : 'remoteSshPrivate');
        if (key.hasPair) kind.textContent += ' · ' + translate(key.isPublic ? 'remoteSshPairedPrivate' : 'remoteSshPairedPublic');
        description.append(name, kind);
        row.append(description);
        if (!key.isPublic) {
          const button = document.createElement('button');
          button.type = 'button';
          button.dataset.remote = 'useKey';
          button.dataset.keyPath = key.path;
          button.textContent = translate('remoteSshUse');
          row.append(button);
        }
        panel.append(row);
      }
      panel.hidden = false;
      get('[data-remote=keys]').setAttribute('aria-expanded', 'true');
    });
  }
  function closeKeys() {
    get('.remote-keys').hidden = true;
    get('[data-remote=keys]').setAttribute('aria-expanded', 'false');
  }
  dialog.addEventListener('cancel', event => {
    if (dialog.hasAttribute('aria-busy')) event.preventDefault();
  });
  dialog.addEventListener('close', () => {
    for (const input of dialog.querySelectorAll('input[type=password]')) input.value = '';
  });
  dialog.addEventListener('change', event => {
    if (event.target.name === 'allowDriveUpload') allowDriveUpload = event.target.checked;
    if (event.target.name === 'protocol') {
      const next = event.target.value;
      const previousKind = formKind(protocolChoice);
      const nextKind = formKind(next);
      const crossing = previousKind !== nextKind;
      if (crossing && previousKind !== 'googleDrive') {
        const values = profileValues(get('form'), previousKind === 's3' ? s3Fields : networkFields);
        if (previousKind === 'network') values.networkProtocol = protocolChoice;
        drafts[previousKind] = values;
      }
      if (next !== protocolChoice) bookmark = undefined;
      protocolChoice = next;
      if (crossing) {
        render();
        get('[name=protocol]').focus();
        if (next === 'googleDrive') {
          request('google_drive_status', {}, result => { google = result; render(); });
        }
      } else updateProtocol(true);
    }
    if (['host', 'port'].includes(event.target.name)) {
      const fingerprint = get('[name=fingerprint]');
      fingerprint.value = '';
      get('.remote-fingerprint').hidden = true;
    }
  });
  dialog.addEventListener('click', event => {
    const button = event.target.closest('button');
    if (!button || button.disabled || dialog.hasAttribute('aria-busy')) return;
    if (button.dataset.remotePath) { browse(button.dataset.remotePath); return; }
    if (button.dataset.googleOpen) {
      request('open_google_drive_file', { component: button.dataset.googleOpen }, () => {});
      return;
    }
    const updateGoogle = result => { google = result; view = undefined; render(); };
    switch (button.dataset.remote) {
      case 'googleImport': request('import_google_drive_credentials', {}, updateGoogle); break;
      case 'googleAuthorize': request('authorize_google_drive', { allowUpload: allowDriveUpload }, updateGoogle, translate('googleBrowserContinue')); break;
      case 'googleSignOut':
        request('sign_out_google_drive', {}, result => { allowDriveUpload = false; updateGoogle(result); });
        break;
      case 'settings': openSettings(); break;
      case 'disconnect': request('disconnect_remote', {}, () => { view = undefined; render(); }); break;
      case 'refresh': browse(view.path); break;
      case 'up': browse(view.path.slice(0, view.path.lastIndexOf('/')) || '/'); break;
      case 'queue':
        dialog.close();
        openQueue();
        break;
      case 'bookmark': {
        const form = get('.remote-bookmark-form');
        form.hidden = !form.hidden;
        if (!form.hidden) {
          form.elements.bookmarkName.value ||= view.server.slice(0, 120);
          form.elements.bookmarkName.select();
        }
        break;
      }
      case 'upload':
      case 'uploadFolder':
        request('queue_remote_upload', { path: view.path, sessionId: view.session_id,
          folder: button.dataset.remote === 'uploadFolder' }, count => {
          if (count) get('.remote-error').textContent = translate('remoteQueueAdded');
        });
        break;
      case 'download':
      case 'downloadFolder':
        request('queue_remote_download', { path: view.path, sessionId: view.session_id,
          component: button.dataset.component, folder: button.dataset.remote === 'downloadFolder' }, added => {
          if (added) get('.remote-error').textContent = translate('remoteQueueAdded');
        });
        break;
      case 'keys':
        if (get('.remote-keys').hidden) loadKeys();
        else closeKeys();
        break;
      case 'refreshKeys':
        loadKeys();
        break;
      case 'useKey':
        get('[name=keyPath]').value = button.dataset.keyPath;
        closeKeys();
        get('[name=keyPath]').focus();
        break;
      case 'chooseKey':
        request('choose_remote_ssh_key', {}, path => { if (path) get('[name=keyPath]').value = path; });
        break;
      case 'probe': {
        const elements = get('form').elements;
        if (!elements.host.reportValidity() || !elements.port.reportValidity()) break;
        request('probe_remote', { host: elements.host.value, port: Number(elements.port.value) }, value => {
          // Display an observed value as a hint. Only user-entered, verified fingerprints are submitted.
          const observed = get('.remote-fingerprint');
          observed.textContent = value;
          observed.hidden = false;
        });
        break;
      }
    }
  });
  dialog.addEventListener('submit', event => {
    event.preventDefault();
    if (dialog.hasAttribute('aria-busy')) return;
    if (event.target.matches('.remote-bookmark-form')) {
      request('remote_bookmark_save', { sessionId: view.session_id, path: view.path,
        name: event.target.elements.bookmarkName.value }, () => {
        event.target.hidden = true;
        get('.remote-error').textContent = translate('remoteBookmarkSaved');
      });
      return;
    }
    const values = Object.fromEntries(new FormData(event.target));
    const protocol = values.protocol;
    if (protocol === 'googleDrive') {
      request('connect_google_drive', { startPath: bookmark?.profile.startPath, expectedAccount: bookmark?.profile.account }, result => {
        bookmark = undefined;
        saveProfile({ ...readProfile(), protocol });
        view = result;
        render();
      });
      return;
    }
    if (protocol === 's3') {
      const { bucket, region, endpoint, accessKeyId, secretAccessKey, sessionToken } = values;
      const forcePathStyle = values.forcePathStyle === 'on';
      const prefix = values.startPath === '' ? '/' : values.startPath;
      const startPath = prefix.startsWith('/') ? prefix : '/' + prefix;
      const config = { bucket, region, endpoint, accessKeyId, secretAccessKey, sessionToken, forcePathStyle };
      event.target.elements.secretAccessKey.value = '';
      event.target.elements.sessionToken.value = '';
      request('connect_s3', { config, startPath }, result => {
        bookmark = undefined;
        drafts.s3 = { bucket, region, endpoint, startPath, forcePathStyle };
        saveProfile({ ...readProfile(), protocol, s3: drafts.s3 });
        view = result;
        render();
      });
      return;
    }
    const config = { ...values, port: Number(values.port), share: values.share ?? '', domain: values.domain ?? '',
      guest: ['ftp', 'ftps', 'smb'].includes(protocol) && values.guest === 'on',
      allowPlain: protocol === 'ftp' && values.allowPlain === 'on',
      fingerprint: isSsh(protocol) ? values.fingerprint.trim() : null,
      keyPath: isSsh(protocol) ? values.keyPath : null };
    event.target.elements.password.value = '';
    request('connect_remote', { config }, result => {
      bookmark = undefined;
      drafts.network = Object.fromEntries(networkFields.map(field => [field, values[field]]));
      drafts.network.guest = config.guest;
      drafts.network.allowPlain = config.allowPlain;
      drafts.network.networkProtocol = protocol;
      saveProfile({ ...readProfile(), ...drafts.network, protocol });
      view = result;
      render();
    });
  });
  async function sync() {
    if (dialog.hasAttribute('aria-busy')) return;
    const status = await invoke('remote_status');
    view = bookmark ? undefined : status || undefined;
    if (configure) {
      if (view?.google_path) protocolChoice = 'googleDrive';
      if ((protocolChoice || readProfile().protocol) === 'googleDrive') google = await invoke('google_drive_status');
    }
    render();
  }
  window.addEventListener('focus', () => {
    if (dialog.open || (configure && dialog.isConnected && view)) sync().catch(feedback);
  });
  return async bookmarkId => {
    if (dialog.hasAttribute('aria-busy')) {
      if (!configure) refreshPending = true;
      return;
    }
    if (configure && bookmarkId) {
      bookmark = await invoke('remote_bookmark_get', { id: bookmarkId });
      protocolChoice = bookmark.profile.protocol;
    }
    await sync();
    if (!configure && !dialog.open) dialog.showModal();
  };
}
