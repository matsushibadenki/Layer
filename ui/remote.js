import { icon } from './icons.js';

const words = {
  en: ['Connect to Server', 'Protocol', 'Server', 'Port', 'Username', 'Password or key passphrase', 'Initial folder', 'SSH host fingerprint', 'Read fingerprint', 'Verify the fingerprint with your server administrator before connecting.', 'Private key path (optional)', 'Share', 'Domain (optional)', 'Guest / anonymous', 'Allow unencrypted FTP', 'Connect', 'Disconnect', 'Parent folder', 'Connection timed out.', 'Enter a hostname or IP address and a valid port.', 'FTP sends credentials without encryption. Explicit permission is required.', 'Enter a verified SSH host fingerprint.', 'The server is disconnected.', 'Close', 'Refresh', 'No items', 'Name', 'Size', 'Working…'],
  ja: ['サーバーへ接続', 'プロトコル', 'サーバー', 'ポート', 'ユーザー名', 'パスワード／鍵のパスフレーズ', '開始フォルダ', 'SSH ホスト鍵の指紋', '指紋を取得', '接続前にサーバー管理者から得た指紋と照合してください。', '秘密鍵のパス（任意）', '共有名', 'ドメイン（任意）', 'ゲスト／匿名', '暗号化なしの FTP を許可', '接続', '切断', '親フォルダ', '接続がタイムアウトしました。', 'ホスト名または IP アドレスと有効なポートを入力してください。', 'FTP の認証情報は暗号化されません。許可を選択してください。', '照合済みの SSH ホスト鍵の指紋を入力してください。', 'サーバーは切断されています。', '閉じる', '再読み込み', '項目がありません', '名前', 'サイズ', '処理中…'],
  'zh-CN': ['连接服务器', '协议', '服务器', '端口', '用户名', '密码或密钥口令', '起始文件夹', 'SSH 主机指纹', '读取指纹', '连接前请向服务器管理员核对指纹。', '私钥路径（可选）', '共享名', '域（可选）', '来宾／匿名', '允许未加密的 FTP', '连接', '断开连接', '上级文件夹', '连接超时。', '请输入主机名或 IP 地址以及有效端口。', 'FTP 会以明文发送凭据，必须明确允许。', '请输入已核对的 SSH 主机指纹。', '服务器已断开连接。', '关闭', '刷新', '没有项目', '名称', '大小', '正在处理…']
};
const ports = { sftp: 22, ftps: 21, ftp: 21, smb: 445, webdav: 443 };
const protocols = { sftp: 'SFTP', ftps: 'FTP over TLS', ftp: 'FTP', smb: 'SMB', webdav: 'WebDAV HTTPS' };
const errors = { remoteTimeout: 18, remoteInvalidHost: 19, remotePlain: 20, remoteFingerprintRequired: 21, remoteDisconnected: 22 };

export function remoteLabel(locale) {
  return words[locale][0];
}

export function remoteBrowser(invoke, locale, translate, dialog, configure, openSettings) {
  let view;
  const t = index => words[locale()][index];
  const get = selector => dialog.querySelector(selector);
  const feedback = error => { get('.remote-error').textContent = error ? (errors[error] === undefined ? translate(String(error)) : t(errors[error])) : ''; };
  function field(index, name, type = 'text', attributes = '') {
    return '<label>' + t(index) + '<input name="' + name + '" type="' + type + '" ' + attributes + '></label>';
  }
  function control(index, name, glyph) {
    return '<button type="button" class="tool" data-remote="' + name + '" aria-label="' + t(index) + '" title="' + t(index) + '">' + icon(glyph) + '</button>';
  }
  const profileFields = ['protocol', 'host', 'port', 'username', 'startPath', 'fingerprint', 'share', 'domain', 'keyPath'];
  function readProfile() {
    try { return JSON.parse(localStorage.getItem('layer-server-profile')) || {}; } catch { return {}; }
  }
  function render() {
    dialog.innerHTML = (configure ? '' : '<div class="remote-heading"><h2 id="remote-title">' + t(0) + '</h2>' + control(23, 'close', 'close') + '</div>') +
      '<p class="remote-error" role="status"></p>' +
      (view ? '<div class="remote-location">' + (configure ? '' : control(17, 'up', 'back') + control(24, 'refresh', 'refresh')) +
        '<strong></strong><button type="button" data-remote="disconnect">' + t(16) + '</button></div>' +
        (configure ? '' : '<div class="remote-list"><div class="remote-columns"><span>' + t(26) + '</span><span>' + t(27) + '</span></div><div class="remote-results"></div></div>') : !configure ?
        '<button type="button" class="ai-control" data-remote="settings">' + translate('settings') + '</button>' :
        '<form class="remote-form" autocomplete="off"><label>' + t(1) + '<select name="protocol">' +
        Object.entries(protocols).map(([value, name]) => '<option value="' + value + '">' + name + '</option>').join('') +
        '</select></label>' + field(2, 'host', 'text', 'required spellcheck="false" placeholder="server.example"') +
        field(3, 'port', 'number', 'min="1" max="65535" required value="22"') +
        field(4, 'username') + field(5, 'password', 'password') +
        field(6, 'startPath', 'text', 'required value="/" spellcheck="false"') +
        '<div class="remote-auth" data-protocols="sftp">' + field(7, 'fingerprint', 'text', 'spellcheck="false"') +
        '<button type="button" data-remote="probe">' + t(8) + '</button><code class="remote-fingerprint" hidden></code><small>' + t(9) + '</small>' + field(10, 'keyPath') + '</div>' +
        '<div class="remote-auth" data-protocols="smb">' + field(11, 'share') + field(12, 'domain') + '</div>' +
        '<label class="remote-check" data-protocols="ftp ftps smb"><input name="guest" type="checkbox">' + t(13) + '</label>' +
        '<label class="remote-check" data-protocols="ftp"><input name="allowPlain" type="checkbox">' + t(14) + '</label>' +
        '<button type="submit">' + t(15) + '</button></form>');
    if (view) {
      get('.remote-location strong').textContent = view.server + '  ' + view.path;
      if (configure) return;
      get('[data-remote=up]').disabled = view.path === '/';
      const results = get('.remote-results');
      for (const item of view.entries) {
        const component = item.path_component ?? item.name;
        const folder = item.file_type === 'Directory';
        const browsable = folder && !/[\\/\0\r\n]/.test(component) && !['.', '..'].includes(component);
        const row = document.createElement(browsable ? 'button' : 'div');
        row.className = 'remote-entry';
        row.innerHTML = '<span class="item-name">' + icon(folder ? 'folder' : 'file') + '<span></span></span><span></span>';
        row.firstElementChild.lastElementChild.textContent = item.name;
        row.lastElementChild.textContent = folder ? '—' : new Intl.NumberFormat(locale()).format(item.size) + ' B';
        row.title = item.name;
        if (browsable) {
          row.type = 'button';
          row.dataset.remotePath = (view.path === '/' ? '' : view.path) + '/' + component;
        }
        results.append(row);
      }
      if (!view.entries.length) results.textContent = t(25);
    } else if (configure) {
      const form = get('form');
      for (const [key, value] of Object.entries(readProfile())) {
        if (profileFields.includes(key) && typeof value === 'string') form.elements[key].value = value;
      }
      updateProtocol(false);
    }
  }
  function updateProtocol(resetPort) {
    const form = get('form');
    const protocol = form.elements.protocol.value;
    if (resetPort) {
      form.elements.port.value = ports[protocol];
      form.elements.fingerprint.value = '';
      get('.remote-fingerprint').hidden = true;
      form.elements.allowPlain.checked = false;
    }
    for (const group of form.querySelectorAll('[data-protocols]')) {
      group.hidden = !group.dataset.protocols.split(' ').includes(protocol);
    }
    form.elements.fingerprint.required = protocol === 'sftp';
    form.elements.share.required = protocol === 'smb';
  }
  async function request(command, args, onSuccess) {
    dialog.setAttribute('aria-busy', 'true');
    const controls = [...dialog.querySelectorAll('button, input, select')].filter(el => !el.disabled);
    controls.forEach(el => { el.disabled = true; });
    get('.remote-error').textContent = t(28);
    try {
      const result = await invoke(command, args);
      feedback();
      onSuccess(result);
    }
    catch (error) { feedback(error); }
    finally {
      controls.forEach(el => { el.disabled = false; });
      dialog.removeAttribute('aria-busy');
    }
  }
  const browse = path => request('browse_remote', { path }, result => { view = result; render(); });
  dialog.addEventListener('cancel', event => {
    if (dialog.hasAttribute('aria-busy')) event.preventDefault();
  });
  dialog.addEventListener('close', () => {
    const password = get('[name=password]');
    if (password) password.value = '';
  });
  dialog.addEventListener('change', event => {
    if (event.target.name === 'protocol') updateProtocol(true);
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
    switch (button.dataset.remote) {
      case 'settings': openSettings(); break;
      case 'close': dialog.close(); break;
      case 'disconnect': request('disconnect_remote', {}, () => { view = undefined; render(); }); break;
      case 'refresh': browse(view.path); break;
      case 'up': browse(view.path.slice(0, view.path.lastIndexOf('/')) || '/'); break;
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
    const values = Object.fromEntries(new FormData(event.target));
    const protocol = values.protocol;
    const config = { ...values, port: Number(values.port), share: values.share ?? '', domain: values.domain ?? '',
      guest: protocol !== 'sftp' && protocol !== 'webdav' && values.guest === 'on',
      allowPlain: protocol === 'ftp' && values.allowPlain === 'on',
      fingerprint: protocol === 'sftp' ? values.fingerprint.trim() : null,
      keyPath: protocol === 'sftp' ? values.keyPath.trim() : null };
    event.target.elements.password.value = '';
    request('connect_remote', { config }, result => {
      const profile = Object.fromEntries(profileFields.map(field => [field, values[field]]));
      try { localStorage.setItem('layer-server-profile', JSON.stringify(profile)); } catch {}
      view = result;
      render();
    });
  });
  async function sync() {
    if (dialog.hasAttribute('aria-busy')) return;
    const status = await invoke('remote_status');
    view = status || undefined;
    render();
  }
  window.addEventListener('focus', () => {
    if (dialog.open || (configure && dialog.isConnected && view)) sync().catch(feedback);
  });
  return async () => {
    if (dialog.hasAttribute('aria-busy')) return;
    await sync();
    if (!configure && !dialog.open) dialog.showModal();
  };
}
