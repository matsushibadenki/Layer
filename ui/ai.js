import { windowBar } from './window-bar.js';
import { playMotion } from './motion.js';

const text = {
  en: ['AI', 'Provider', 'Model', 'API key', 'Set key', 'Remove key', 'Continue with ChatGPT', 'Use another account', 'Sign out', 'Ready', 'Choose a credential', 'Question', 'Ask', 'Answer', 'Close', 'Working…', 'Follow the sign-in steps in your browser.', 'Check the model, key, or question.', 'Add an API key or sign in first.', 'Sign-in or authentication failed.', 'ChatGPT plan usage is unavailable or permission was declined.', 'This key has insufficient access.', 'The usage limit was reached.', 'The selected model or request was rejected.', 'The connection failed. Try again.', 'No complete text answer was returned.', 'Sign-in timed out.', 'Signed out locally. Remote revocation could not be confirmed.', 'Another operation is in progress.', 'Only the question you enter is sent. Keys and sessions last until you quit.', 'Using ChatGPT plan', 'Manage usage', 'Eligible requests use your ChatGPT plan. Review usage in ChatGPT settings.', 'Got it'],
  ja: ['AI', 'プロバイダー', 'モデル', 'API キー', 'キーを設定', 'キーを削除', 'Continue with ChatGPT', '別のアカウントを使用', 'サインアウト', '利用可能', '認証が必要です', '質問', '送信', '回答', '閉じる', '処理中…', 'ブラウザでサインインを続けてください。', 'モデル、キー、質問の入力内容を確認してください。', 'API キーを設定するか、サインインしてください。', 'サインインまたは認証に失敗しました。', 'ChatGPT プランでの利用が許可されていません。', 'このキーには必要な権限がありません。', '利用上限に達しました。', '選択したモデルまたはリクエストを利用できません。', '通信に失敗しました。再試行してください。', '完全なテキスト回答を受け取れませんでした。', 'サインインがタイムアウトしました。', '端末からサインアウトしました。サーバー側の失効は確認できませんでした。', '別の処理を実行中です。', '入力した質問だけを送信します。キーとセッションはアプリを閉じるまで保持します。', 'ChatGPT プランを使用中', '利用状況を管理', '対象のリクエストは ChatGPT プランの利用枠を使います。利用状況は ChatGPT の設定で確認できます。', '確認'],
  'zh-CN': ['AI', '服务商', '模型', 'API 密钥', '设置密钥', '移除密钥', 'Continue with ChatGPT', '使用其他账户', '退出登录', '可用', '需要凭据', '提问', '发送', '回答', '关闭', '处理中…', '请在浏览器中继续登录。', '请检查模型、密钥或问题。', '请先设置 API 密钥或登录。', '登录或身份验证失败。', 'ChatGPT 套餐用量不可用或授权被拒绝。', '此密钥权限不足。', '已达到用量限制。', '所选模型或请求被拒绝。', '连接失败，请重试。', '未收到完整的文本回答。', '登录超时。', '已在本地退出登录，无法确认服务器端撤销。', '另一项操作正在进行。', '仅发送您输入的问题。密钥和会话保留至退出应用。', '正在使用 ChatGPT 套餐', '管理用量', '符合条件的请求会使用 ChatGPT 套餐额度。可在 ChatGPT 设置中查看用量。', '知道了']
};
const providers = {
  chatgpt: ['ChatGPT', 'gpt-6.2-sol'],
  openai: ['OpenAI API', 'gpt-6.2-sol'],
  gemini: ['Gemini API', 'gemini-3.5-flash-lite'],
  claude: ['Claude API', 'claude-sonnet-4-6']
};
const errors = { aiInput:17, aiCredential:18, aiAuth:19, aiDenied:20, aiAccess:21, aiQuota:22, aiModel:23, aiNetwork:24, aiResponse:25, aiTimeout:26, aiRevoke:27, aiBusy:28 };

export function aiPanel(invoke, locale, panel, { configure, openSettings, settingsLabel, closeLabel }) {
  const get = selector => panel.querySelector(selector);
  const t = index => text[locale()][index];
  let models = {};
  let provider = 'chatgpt';
  let credentials = {};
  let busy = false;

  function loadModel() {
    try {
      const saved = JSON.parse(localStorage.getItem('layer-ai-models') || '{}');
      if (Object.hasOwn(providers, saved.provider)) provider = saved.provider;
      models = saved.models || {};
    } catch { /* Keep defaults if preferences are unavailable. */ }
  }
  function saveModel() {
    models[provider] = get('#ai-model').value;
    try { localStorage.setItem('layer-ai-models', JSON.stringify({ provider, models })); } catch {}
  }
  function credentialControls() {
    if (provider === 'chatgpt') {
      return credentials.chatgpt
        ? '<button class="ai-control" type="button" data-ai="usage">' + t(31) + '</button>' +
          '<button class="ai-control" type="button" data-ai="signout">' + t(8) + '</button>'
        : '<button class="ai-control ai-signin" type="button" data-oai-siwc-button data-ai="signin">' + t(6) + '</button>' +
          '<button class="ai-control" type="button" data-ai="other">' + t(7) + '</button>';
    }
    return '<label>' + t(3) + '<input id="ai-key" type="password" autocomplete="off" spellcheck="false" maxlength="4096"></label>' +
      '<button class="ai-control" type="button" data-ai="key">' + t(4) + '</button>' +
      (credentials[provider] ? '<button class="ai-control" type="button" data-ai="forget">' + t(5) + '</button>' : '');
  }

  function renderCredential() {
    if (configure) get('.ai-credentials').innerHTML = credentialControls();
    else {
      const model = models[provider] || providers[provider][1];
      const name = get('.ai-current');
      name.textContent = model;
      name.title = providers[provider][0] + ' · ' + model;
    }
    get('.ai-ready').textContent = credentials[provider] ? t(provider === 'chatgpt' ? 30 : 9) : t(10);
    if (!configure) get('.ai-send').disabled = busy || !credentials[provider];
  }

  async function run(command, args = {}) {
    busy = true;
    panel.setAttribute('aria-busy', 'true');
    get('.ai-status').textContent = command === 'ai_sign_in' ? t(16) : t(15);
    const active = [...panel.querySelectorAll('button, input, select, textarea')].filter(el => !el.disabled && !el.hasAttribute('data-window-close'));
    active.forEach(el => { el.disabled = true; });
    try {
      const result = await invoke(command, args);
      if (command === 'ai_ask') {
        get('.ai-answer').textContent = result;
        const answer = get('.ai-result');
        answer.hidden = false;
        playMotion(answer, 'content');
      }
      if (command === 'ai_sign_in' && result) {
        const welcome = get('.ai-welcome');
        welcome.hidden = false;
        playMotion(welcome, 'fromBottom');
      }
      get('.ai-status').textContent = '';
    } catch (error) {
      get('.ai-status').textContent = t(errors[String(error)] ?? 24);
    } finally {
      if (command !== 'ai_ask' || provider === 'chatgpt') {
        try { credentials = await invoke('ai_status'); } catch { /* Previous state is still shown. */ }
      }
      active.forEach(el => { el.disabled = false; });
      busy = false;
      panel.removeAttribute('aria-busy');
      renderCredential();
    }
  }

  panel.addEventListener('change', event => {
    if (event.target.id === 'ai-model') { saveModel(); return; }
    if (event.target.id !== 'ai-provider') return;
    models[provider] = get('#ai-model').value;
    provider = event.target.value;
    get('.ai-welcome').hidden = true;
    get('#ai-model').value = models[provider] ?? providers[provider][1];
    get('.ai-status').textContent = '';
    saveModel();
    renderCredential();
    playMotion(get('.ai-credentials'), 'content');
  });
  panel.addEventListener('click', event => {
    const name = event.target.closest('[data-ai]')?.dataset.ai;
    if (!name || busy) return;
    if (name === 'settings') { openSettings(); return; }
    if (name === 'usage') run('ai_usage');
    if (name === 'acknowledge') {
      get('.ai-welcome').hidden = true;
      renderCredential();
      get('#ai-provider')?.focus();
    }
    if (name === 'signin' || name === 'other') run('ai_sign_in', { newAccount: name === 'other' });
    if (name === 'signout') {
      get('.ai-welcome').hidden = true;
      run('ai_sign_out');
    }
    if (name === 'forget') run('ai_save_key', { provider, key: null });
    if (name === 'key') {
      const input = get('#ai-key');
      const key = input.value;
      input.value = '';
      run('ai_save_key', { provider, key });
    }
  });
  panel.addEventListener('submit', event => {
    event.preventDefault();
    if (configure || busy || !credentials[provider]) return;
    const model = models[provider] || providers[provider][1];
    const prompt = get('#ai-prompt').value;
    models[provider] = model;
    get('.ai-result').hidden = true;
    run('ai_ask', { provider, model, prompt });
  });

  async function sync() {
    if (busy || !panel.isConnected || !get('.ai-ready')) return;
    loadModel();
    try { credentials = await invoke('ai_status'); } catch { credentials = {}; }
    if (!busy && panel.isConnected && get('.ai-ready')) renderCredential();
  }
  if (!configure) {
    window.addEventListener('focus', sync);
    window.addEventListener('storage', event => { if (event.key === 'layer-ai-models') sync(); });
  }
  function localizeWindow() {
    const closeButton = get('[data-window-close]');
    closeButton.title = closeLabel();
    closeButton.setAttribute('aria-label', closeButton.title);
    get('[data-ai="settings"]').textContent = settingsLabel();
    get('#ai-prompt').setAttribute('aria-label', t(11));
    get('.ai-privacy').title = t(29);
    get('.ai-privacy').textContent = t(29);
    get('.ai-send').textContent = t(12);
    get('.ai-result h3').textContent = t(13);
    renderCredential();
  }
  return async () => {
    if (!configure && get('#ai-question')) {
      localizeWindow();
      return;
    }
    if (busy) return;
    loadModel();
    panel.classList.toggle('ai-window', !configure);
    panel.innerHTML = (configure ? '' :
      windowBar({
        title: 'AI', closeLabel: closeLabel(), draggable: Boolean(window.__TAURI__),
        details: '<span class="ai-current"></span>',
        actions: '<button class="ai-control ai-settings" type="button" data-ai="settings"></button>'
      })) +
      (configure ? '<div class="ai-selectors"><label>' + t(1) + '<select id="ai-provider">' +
      Object.entries(providers).map(([id, [name]]) => '<option value="' + id + '">' + name + '</option>').join('') +
      '</select></label><label>' + t(2) + '<input id="ai-model" required form="ai-question" maxlength="128" spellcheck="false"></label></div>' +
      '<div class="ai-credentials"></div>' +
      '<section class="ai-welcome" hidden><p>' + t(32) + '</p><button class="ai-control" type="button" data-ai="acknowledge">' + t(33) + '</button></section>' :
      '<form id="ai-question"><div class="ai-window-body">' +
      '<div class="ai-composer"><textarea id="ai-prompt" required maxlength="16000"></textarea>' +
      '<button class="ai-send" disabled type="submit"></button></div>' +
      '<div class="ai-status" role="status"></div><section class="ai-result" hidden><h3></h3><div class="ai-answer"></div></section></div>' +
      '<footer class="ai-footer"><small class="ai-privacy"></small><small class="ai-ready" role="status"></small></footer></form>') +
      (configure ? '<div class="ai-ready" role="status"></div><div class="ai-status" role="status"></div>' : '');
    if (configure) {
      get('#ai-provider').value = provider;
      get('#ai-model').value = models[provider] ?? providers[provider][1];
    } else {
      localizeWindow();
      get('#ai-prompt').focus();
    }
    await sync();
  };
}
