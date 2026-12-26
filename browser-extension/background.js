const DEFAULTS = { port: 17891, token: '', intercept: false };
const get = async () => ({ ...DEFAULTS, ...(await chrome.storage.local.get(DEFAULTS)) });
const base = (settings) => `http://127.0.0.1:${Number(settings.port) || 17891}`;
const headers = (settings) => ({ 'Content-Type': 'application/json', 'X-RDM-Token': settings.token || '' });
const valid = (url) => { try { const parsed = new URL(url); return ['http:', 'https:'].includes(parsed.protocol); } catch { return false; } };

async function send(url, referer = '') {
  if (!valid(url)) throw new Error('Only HTTP and HTTPS URLs can be sent to RDM.');
  const settings = await get();
  if (!settings.token) throw new Error('Open extension options and paste the RDM bridge token.');
  const body = { url };
  if (referer && valid(referer)) body.headers = { Referer: referer };
  const response = await fetch(`${base(settings)}/downloads`, { method: 'POST', headers: headers(settings), body: JSON.stringify(body) });
  if (!response.ok) throw new Error(response.status === 401 ? 'Token rejected. Copy the current token from RDM Settings.' : `RDM returned HTTP ${response.status}.`);
  return response.json();
}

async function health() {
  const settings = await get();
  try { const response = await fetch(`${base(settings)}/health`, { method: 'GET', cache: 'no-store' }); if (!response.ok) return false; const data = await response.json(); return data.app === 'RDM'; } catch { return false; }
}

async function notify(title, message) { try { await chrome.notifications.create({ type: 'basic', iconUrl: 'icons/icon48.png', title, message }); } catch { /* notifications are optional */ } }

chrome.runtime.onInstalled.addListener(() => {
  chrome.contextMenus.removeAll(() => chrome.contextMenus.create({ id: 'rdm-send', title: 'Send link to RDM', contexts: ['link'] }));
});

chrome.contextMenus.onClicked.addListener(async (info) => {
  if (info.menuItemId !== 'rdm-send' || !info.linkUrl) return;
  try { await send(info.linkUrl, info.pageUrl); await notify('Sent to RDM', 'The download was added to the queue.'); }
  catch (error) { await notify('RDM could not add the link', String(error.message || error)); }
});

chrome.downloads.onCreated.addListener(async (item) => {
  const settings = await get();
  if (!settings.intercept || !valid(item.url) || item.state === 'complete') return;
  try { await send(item.url, item.referrer || ''); await chrome.downloads.cancel(item.id); await notify('RDM took over', item.filename || item.url); }
  catch (error) { await notify('RDM interception failed', String(error.message || error)); }
});

chrome.runtime.onMessage.addListener((message, _sender, reply) => {
  const task = message?.type === 'send' ? send(message.url) : message?.type === 'health' ? health() : message?.type === 'show' ? (async () => { const settings = await get(); const response = await fetch(`${base(settings)}/show`, { method: 'POST', headers: headers(settings) }); if (!response.ok) throw new Error(`RDM returned HTTP ${response.status}.`); return true; })() : Promise.reject(new Error('Unknown request.'));
  task.then((result) => reply({ ok: true, result })).catch((error) => reply({ ok: false, error: String(error.message || error) }));
  return true;
});
