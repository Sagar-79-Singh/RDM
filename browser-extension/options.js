const defaults = { port: 17891, token: '', intercept: false };
const port = document.querySelector('#port');
const token = document.querySelector('#token');
const intercept = document.querySelector('#intercept');
const message = document.querySelector('#message');
chrome.storage.local.get(defaults).then((value) => { port.value = value.port; token.value = value.token; intercept.checked = value.intercept; });
document.querySelector('#save').addEventListener('click', async () => { const value = Number(port.value); if (!Number.isInteger(value) || value < 1 || value > 65535) { message.textContent = 'Port must be between 1 and 65535.'; return; } await chrome.storage.local.set({ port: value, token: token.value.trim(), intercept: intercept.checked }); message.textContent = 'Saved.'; });
