// SPDX-License-Identifier: AGPL-3.0-or-later
// Player self-service: login, authenticator state, and turning the authenticator off.

const HEADERS = Object.freeze({ 'X-Cursed-Mists-Admin': '1', 'Content-Type': 'application/json' });
const status = document.getElementById('status');
const loginForm = document.getElementById('login');
const signedIn = document.getElementById('signed-in');

function show(player) {
  loginForm.hidden = Boolean(player);
  signedIn.hidden = !player;
  if (!player) return;
  document.getElementById('who').textContent = player.username;
  document.getElementById('totp-state').textContent = player.totp
    ? 'The authenticator is on.'
    : 'The authenticator is off.';
  document.getElementById('totp-off').hidden = !player.totp;
}

async function refresh() {
  const response = await fetch('/api/account/me');
  if (!response.ok) {
    show(null);
    return;
  }
  show(await response.json());
}

loginForm.addEventListener('submit', async (event) => {
  event.preventDefault();
  status.textContent = '';
  const body = JSON.stringify({
    username: document.getElementById('username').value,
    password: document.getElementById('password').value,
    totp_code: document.getElementById('totp-code').value,
  });
  const response = await fetch('/api/account/login', { method: 'POST', headers: HEADERS, body });
  if (!response.ok) {
    status.textContent = (await response.text()) || `Login failed (${response.status}).`;
    return;
  }
  show(await response.json());
});

document.getElementById('totp-off').addEventListener('submit', async (event) => {
  event.preventDefault();
  status.textContent = '';
  const body = JSON.stringify({ totp_code: document.getElementById('off-code').value });
  const response = await fetch('/api/account/totp/off', { method: 'POST', headers: HEADERS, body });
  if (!response.ok) {
    status.textContent = (await response.text()) || `Could not turn the authenticator off (${response.status}).`;
    return;
  }
  await refresh();
});

document.getElementById('logout').addEventListener('click', async () => {
  await fetch('/api/account/logout', { method: 'POST', headers: HEADERS });
  show(null);
});

refresh().catch((error) => {
  status.textContent = `Account page failed: ${error.message ?? error}`;
});
