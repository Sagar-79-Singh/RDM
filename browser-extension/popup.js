const status = document.querySelector('#status');
const message = document.querySelector('#message');
const request = (type, extra = {}) => chrome.runtime.sendMessage({ type, ...extra });
const update = async () => { const response = await request('health'); status.textContent = response.ok && response.result ? 'Connected to RDM' : 'RDM is not running or the port is wrong'; status.classList.toggle('online', !!(response.ok && response.result)); };
document.querySelector('#send').addEventListener('click', async () => { message.textContent = ''; const url = document.querySelector('#url').value.trim(); const response = await request('send', { url }); message.textContent = response.ok ? 'Added to RDM.' : response.error; if (response.ok) document.querySelector('#url').value = ''; });
document.querySelector('#show').addEventListener('click', async () => { const response = await request('show'); message.textContent = response.ok ? 'RDM requested to show.' : response.error; });
document.querySelector('#options').addEventListener('click', (event) => { event.preventDefault(); chrome.runtime.openOptionsPage(); });
update();
