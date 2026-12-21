// TIDAL on the iFruit phone (a phone-kit app).
//
// The music plays in the TIDAL desktop app on the PC, signed in to your own account. This page
// talks to tidal-phone-bridge through four files phone-kit lets it use (see app.json):
//   cmd    (append) one JSON command per line: play, toggle, next, list, search...
//   state  (read)   what is playing, the sign-in, the newest answer's id   (the bridge rewrites it)
//   resp   (read)   the newest answer to a list or search, with small covers
//   art    (read)   the now-playing cover: "<key>\n<data URL>"
'use strict';

const POLL_MS = 350;
const STALE_MS = 4000;

// ---- tiny DOM helper ----------------------------------------------------------------------
function h(tag, props, ...kids) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(props || {})) {
    if (v == null || v === false) continue;
    if (k === 'class') el.className = v;
    else if (k === 'html') el.innerHTML = v;
    else if (k.startsWith('on')) el.addEventListener(k.slice(2), v);
    else if (k === 'dataset') Object.assign(el.dataset, v);
    else if (v === true) el.setAttribute(k, '');
    else el.setAttribute(k, v);
  }
  for (const kid of kids.flat()) if (kid != null && kid !== false) el.append(kid.nodeType ? kid : String(kid));
  return el;
}
const $ = (s) => document.querySelector(s);
const main = $('#main');

const ICON = {
  play: '<svg viewBox="0 0 24 24"><path fill="currentColor" d="M8 5.5v13l10.5-6.5z"/></svg>',
  pause: '<svg viewBox="0 0 24 24"><path fill="currentColor" d="M7 5h3.5v14H7zM13.5 5H17v14h-3.5z"/></svg>',
  next: '<svg viewBox="0 0 24 24"><path fill="currentColor" d="M6 6l8.5 6L6 18zM16 6h2.2v12H16z"/></svg>',
  prev: '<svg viewBox="0 0 24 24"><path fill="currentColor" d="M18 6l-8.5 6L18 18zM5.8 6H8v12H5.8z"/></svg>',
  shuffle: '<svg viewBox="0 0 24 24"><path fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" d="M4 7h3c4 0 6 10 10 10h3M4 17h3c1.5 0 2.7-1.4 3.7-3M14 9.5C15 8 16 7 17 7h3M18 4l3 3-3 3M18 14l3 3-3 3"/></svg>',
  repeat: '<svg viewBox="0 0 24 24"><path fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" d="M4 11V9a3 3 0 013-3h12M16 3l3 3-3 3M20 13v2a3 3 0 01-3 3H5M8 21l-3-3 3-3"/></svg>',
  repeat1: '<svg viewBox="0 0 24 24"><path fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" d="M4 11V9a3 3 0 013-3h12M16 3l3 3-3 3M20 13v2a3 3 0 01-3 3H5M8 21l-3-3 3-3"/><text x="12" y="14.5" font-size="7" text-anchor="middle" fill="currentColor" font-family="Segoe UI" font-weight="700">1</text></svg>',
  playlist: '<svg viewBox="0 0 24 24"><path fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" d="M4 6h12M4 11h12M4 16h7"/><path fill="currentColor" d="M16 14.5v5.5l4.5-2.75z"/></svg>',
  mix: '<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="8.5" fill="none" stroke="currentColor" stroke-width="2"/><circle cx="12" cy="12" r="2.5" fill="currentColor"/></svg>',
  album: '<svg viewBox="0 0 24 24"><rect x="3.5" y="3.5" width="17" height="17" rx="2" fill="none" stroke="currentColor" stroke-width="2"/><circle cx="12" cy="12" r="3.5" fill="none" stroke="currentColor" stroke-width="2"/></svg>',
  artist: '<svg viewBox="0 0 24 24"><circle cx="12" cy="8" r="4" fill="none" stroke="currentColor" stroke-width="2"/><path fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" d="M4.5 20c1.5-4 4.2-5.5 7.5-5.5s6 1.5 7.5 5.5"/></svg>',
  track: '<svg viewBox="0 0 24 24"><path fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" d="M9 18V5l11-2v13"/><circle cx="6.5" cy="18" r="2.5" fill="currentColor"/><circle cx="17.5" cy="16" r="2.5" fill="currentColor"/></svg>',
  search: '<svg viewBox="0 0 24 24"><circle cx="10.5" cy="10.5" r="6.5" fill="none" stroke="currentColor" stroke-width="2"/><path stroke="currentColor" stroke-width="2.4" stroke-linecap="round" d="M15.5 15.5L20 20"/></svg>',
};
const NOTE_PH = "url(\"data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24'%3E%3Cpath fill='none' stroke='%23666' stroke-width='2' stroke-linecap='round' d='M9 18V5l11-2v13'/%3E%3Ccircle cx='6.5' cy='18' r='2.5' fill='%23666'/%3E%3Ccircle cx='17.5' cy='16' r='2.5' fill='%23666'/%3E%3C/svg%3E\")";

function cover(src, cls) {
  if (src) return h('img', { src, alt: '', class: cls });
  const ph = h('span', { class: cls ? 'ph ' + cls : 'ph' });
  ph.style.backgroundImage = NOTE_PH;
  return ph;
}

// ---- talking to the bridge -----------------------------------------------------------------
const io = window.phone
  ? { read: (n) => phone.call('file.read', n), append: (n, t) => phone.call('file.append', n, t) }
  : previewIO();

let state = null;
let lastResp = 0;
let nextId = Date.now() * 100;
const waiting = new Map();
let artKey = '';
let artUrl = '';
let gotFirstState;
const firstState = new Promise((r) => { gotFirstState = r; });

async function send(op, args) {
  const id = ++nextId;
  await io.append('cmd', JSON.stringify(Object.assign({ id, op }, args || {})) + '\n');
  return id;
}

function request(op, args) {
  return new Promise((resolve, reject) => {
    send(op, args).then((id) => {
      const timer = setTimeout(() => { waiting.delete(id); reject(new Error('TIDAL took too long to answer')); }, 60000);
      waiting.set(id, { resolve, reject, timer });
    }, reject);
  });
}

function alive() {
  return !!(state && !state.gone && Math.abs(Date.now() - (state.now || 0)) < STALE_MS);
}

async function poll() {
  try {
    const text = await io.read('state');
    if (text) {
      const s = JSON.parse(text);
      state = s;
      if (s.resp && s.resp !== lastResp) {
        lastResp = s.resp;
        readResp();
      }
      if (s.np && s.np.art && s.np.art !== artKey) readArt(s.np.art);
    }
  } catch (e) { /* being rewritten right now: next time */ }
  gotFirstState();
  onState();
  setTimeout(poll, POLL_MS);
}

async function readResp() {
  try {
    const t = await io.read('resp');
    if (!t) return;
    const r = JSON.parse(t);
    const w = waiting.get(r.id);
    if (!w) return;
    waiting.delete(r.id);
    clearTimeout(w.timer);
    if (r.ok) w.resolve(r); else w.reject(new Error(r.error || 'TIDAL said no'));
  } catch (e) { /* try again with the next state */ lastResp = 0; }
}

async function readArt(key) {
  try {
    const t = await io.read('art');
    if (!t) return;
    const nl = t.indexOf('\n');
    if (t.slice(0, nl) !== key) return; // not written yet: the next poll asks again
    artKey = key;
    artUrl = t.slice(nl + 1);
    for (const img of document.querySelectorAll('img.np-art')) img.src = artUrl;
    refreshCovers();
  } catch (e) { /* next poll */ }
}

// ---- now playing helpers ----------------------------------------------------------------------
function np() {
  return state && state.np && state.np.present ? state.np : null;
}
function position(n) {
  if (!n) return 0;
  let p = n.position_ms || 0;
  if (n.status === 'playing' && n.at_ms) p += Date.now() - n.at_ms;
  return Math.max(0, n.duration_ms ? Math.min(n.duration_ms, p) : p);
}
function clock(ms) {
  const s = Math.max(0, Math.floor(ms / 1000));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
}
function playing() {
  const n = np();
  return !!(n && n.status === 'playing');
}
function npArt(n) {
  return n && artKey === n.art ? artUrl : '';
}

function transport(op, extra) {
  send(op, extra).catch((e) => toast(String(e.message || e)));
  setTimeout(onState, 50);
}

// ---- toast ----------------------------------------------------------------------------------
let toastTimer = 0;
let lastMsgAt = 0;
function toast(text) {
  const t = $('#toast');
  t.textContent = text;
  t.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { t.hidden = true; }, 3500);
}

// ---- routing --------------------------------------------------------------------------------
const remembered = new Map(); // route -> index of the row that had focus
let route = '';
let token = 0;

function go(hash) { location.hash = hash; }
function current() { return location.hash.replace(/^#\/?/, ''); }

function render() {
  const prev = route;
  route = current();
  token++;
  if (prev !== route) main.scrollTop = 0;
  const [name, arg] = route.split('/');
  const fn = { now: renderNow, list: renderList, search: renderSearch, setup: renderSetup }[name] || renderHome;
  main.replaceChildren();
  fn(decodeURIComponent(arg || ''));
  onState();
}
window.addEventListener('hashchange', render);

function rememberFocus(el) {
  const rows = [...main.querySelectorAll('.row, .tile')];
  const i = rows.indexOf(el);
  if (i >= 0) remembered.set(route, i);
}

// ---- Home -----------------------------------------------------------------------------------
function renderHome() {
  $('#where').textContent = '';
  const n = np();
  const card = h('button', { class: 'np-card', id: 'npcard', onclick: () => go('now') },
    cover(npArt(n), 'np-art'),
    h('span', { class: 't' },
      h('span', { class: 'k' }, n ? (n.status === 'playing' ? 'Now playing' : 'Paused') : 'TIDAL'),
      h('span', { class: 'line1' }, n ? n.title || 'Unknown track' : 'Nothing playing'),
      h('span', { class: 'line2' }, n ? n.artist : 'Pick something below')));
  const tiles = [
    ['Playlists', 'playlist', 'list/playlists'],
    ['My Mixes', 'mix', 'list/mixes'],
    ['Albums', 'album', 'list/albums'],
    ['Artists', 'artist', 'list/artists'],
    ['Tracks', 'track', 'list/tracks'],
    ['Search', 'search', 'search'],
  ].map(([label, icon, to]) => h('button', { class: 'tile', onclick: (e) => { rememberFocus(e.currentTarget); go(to); } },
    h('i', { html: ICON[icon] }), h('span', {}, label)));
  const i = remembered.get('');
  if (i != null && tiles[i - 0]) tiles[i].setAttribute('autofocus', '');
  else card.setAttribute('autofocus', '');
  main.append(card, h('div', { class: 'grid' }, tiles), h('div', { id: 'status' }));
  homeStatus();
}

function homeStatus() {
  const box = $('#status');
  if (!box) return;
  const parts = [];
  if (!alive()) {
    parts.push(h('div', { class: 'banner' }, h('b', {}, 'The TIDAL helper is not running. '),
      'It starts with the game when tidal-phone is installed. See README.txt in the tidal-phone folder.'));
  } else {
    if (!state.tidal || !state.tidal.running) {
      parts.push(h('div', { class: 'banner' }, h('b', {}, 'TIDAL is closed on your PC. '), 'Music plays through the TIDAL app.',
        h('button', { onclick: () => { send('start_tidal'); toast('Starting TIDAL on your PC…'); } }, 'Open TIDAL')));
    }
    const acc = state.account || {};
    if (!acc.signed_in) {
      parts.push(h('div', { class: 'banner info' },
        h('b', {}, acc.configured ? 'Sign in to see your library. ' : 'Connect your TIDAL account. '),
        'Play, pause and skip work already.',
        h('button', { onclick: () => go('setup') }, acc.configured ? 'Sign in' : 'How to connect')));
    }
  }
  const sig = JSON.stringify([alive(), state && state.tidal, state && state.account]);
  if (box.dataset.sig === sig) return;
  box.dataset.sig = sig;
  box.replaceChildren(...parts);
}

// ---- Now Playing ----------------------------------------------------------------------------
function renderNow() {
  $('#where').textContent = 'Now playing';
  const n = np();
  const ctl = (id, icon, label, fn, big) => h('button', { class: 'ctl' + (big ? ' big' : ''), id, 'aria-label': label, onclick: fn, html: ICON[icon] });
  main.append(h('div', { class: 'now' },
    n && npArt(n) ? h('img', { class: 'art np-art', src: npArt(n), alt: '' }) : h('img', { class: 'art np-art', alt: '' }),
    h('div', { class: 'title', id: 'n-title' }),
    h('div', { class: 'artist', id: 'n-artist' }),
    h('div', { class: 'album', id: 'n-album' }),
    h('div', { class: 'bar' }, h('i', { id: 'n-bar' })),
    h('div', { class: 'times' }, h('span', { id: 'n-pos' }), h('span', { id: 'n-dur' })),
    h('div', { class: 'controls' },
      ctl('c-shuffle', 'shuffle', 'Shuffle', () => transport('shuffle', { on: !(np() && np().shuffle) })),
      ctl('c-prev', 'prev', 'Previous', () => transport('prev')),
      ctl('c-play', playing() ? 'pause' : 'play', 'Play or pause', () => transport('toggle'), true),
      ctl('c-next', 'next', 'Next', () => transport('next')),
      ctl('c-repeat', 'repeat', 'Repeat', () => {
        const r = (np() && np().repeat) || 'none';
        transport('repeat', { mode: r === 'none' ? 'list' : r === 'list' ? 'track' : 'none' });
      })),
    h('div', { class: 'hint' }, 'X play / pause · B back')));
  $('#c-play').setAttribute('autofocus', '');
  nowTick();
}

function nowTick() {
  if (!$('#n-title')) return;
  const n = np();
  $('#n-title').textContent = n ? n.title || 'Unknown track' : 'Nothing playing';
  $('#n-artist').textContent = n ? n.artist : (alive() && state.tidal && state.tidal.running ? 'Pick something from your library' : 'TIDAL is not open');
  $('#n-album').textContent = n ? n.album : '';
  const pos = position(n);
  const dur = n ? n.duration_ms : 0;
  $('#n-bar').style.width = dur ? `${(100 * pos) / dur}%` : '0';
  $('#n-pos').textContent = n ? clock(pos) : '';
  $('#n-dur').textContent = n && dur ? clock(dur) : '';
  const play = $('#c-play');
  const want = playing() ? ICON.pause : ICON.play;
  if (play.dataset.icon !== want) { play.innerHTML = want; play.dataset.icon = want; }
  $('#c-shuffle').classList.toggle('on', !!(n && n.shuffle));
  const rep = $('#c-repeat');
  const r = (n && n.repeat) || 'none';
  rep.classList.toggle('on', r !== 'none');
  const ri = r === 'track' ? ICON.repeat1 : ICON.repeat;
  if (rep.dataset.icon !== ri) { rep.innerHTML = ri; rep.dataset.icon = ri; }
  const img = $('img.np-art');
  if (img && n && npArt(n) && img.getAttribute('src') !== npArt(n)) img.src = npArt(n);
}

// ---- Lists ----------------------------------------------------------------------------------
const TITLES = { playlists: 'Playlists', mixes: 'My Mixes', albums: 'Albums', artists: 'Artists', tracks: 'Tracks' };

function loading(text) {
  return h('div', { class: 'state' }, h('div', { class: 'spin' }), text);
}
function failed(text, retry) {
  return h('div', { class: 'state' }, text, h('br'), h('button', { autofocus: true, onclick: retry }, 'Try again'));
}
function accountReady() {
  return alive() && !!(state.account && state.account.signed_in);
}
function needAccount() {
  const acc = (state && state.account) || {};
  if (accountReady()) return null;
  return h('div', { class: 'state', 'data-blocked': '1' },
    alive() ? (acc.configured ? 'Sign in to TIDAL to see your library.' : 'Connect your TIDAL account to see your library.') : 'The TIDAL helper is not running.',
    h('br'), alive() ? h('button', { autofocus: true, onclick: () => go('setup') }, acc.configured ? 'Sign in' : 'How to connect') : null);
}

function renderList(what) {
  $('#where').textContent = TITLES[what] || what;
  const my = token;
  const blocked = needAccount();
  if (blocked) { main.append(blocked); return; }
  main.append(loading(`Loading ${(TITLES[what] || what).toLowerCase()}…`));
  request('list', { what }).then((r) => {
    if (my !== token) return;
    main.replaceChildren(...sectionsView(r.sections, false, `No ${(TITLES[what] || what).toLowerCase()} in your collection yet.`));
  }, (e) => {
    if (my !== token) return;
    main.replaceChildren(failed(String(e.message || e), () => render()));
  });
}

function sectionsView(sections, headings, empty) {
  const out = [];
  let index = 0;
  const focusAt = remembered.get(route);
  for (const s of sections || []) {
    if (headings) out.push(h('h2', {}, s.title));
    for (const r of s.rows) {
      const i = index++;
      const row = h('button', { class: `row ${r.kind}`, onclick: (e) => { remembered.set(route, i); choose(r, e.currentTarget); } },
        cover(r.art),
        h('span', { class: 't' },
          h('span', { class: 'line1' }, r.explicit ? h('span', { class: 'e' }, 'E') : null, r.title),
          h('span', { class: 'line2' }, r.sub || kindName(r.kind))));
      if ((focusAt == null && i === 0) || focusAt === i) row.setAttribute('autofocus', '');
      out.push(row);
    }
  }
  if (!index) out.push(h('div', { class: 'state' }, empty || 'Nothing here.'));
  return out;
}

function kindName(k) {
  return { album: 'Album', playlist: 'Playlist', mix: 'Mix', artist: 'Artist', track: 'Track' }[k] || '';
}

function choose(r) {
  if (r.kind === 'track') return trackSheet(r);
  play(r);
}

function play(r, mode) {
  const label = r.kind === 'track' && mode !== 'album' ? `${r.title} radio` : r.title;
  send('play', { kind: r.kind, tid: r.id, album: r.album || null, mode: mode || null, label })
    .then(() => toast(`Starting ${label}…`), (e) => toast(String(e.message || e)));
}

function trackSheet(r) {
  const d = $('#sheet');
  d.replaceChildren(
    h('h3', {}, r.title), h('p', {}, r.sub || 'Track'),
    h('button', { autofocus: true, onclick: () => { d.close(); play(r, 'radio'); } }, 'Play track radio'),
    h('button', { onclick: () => { d.close(); play(r, 'album'); } }, 'Play the album'),
    h('button', { onclick: () => d.close() }, 'Cancel'));
  d.showModal();
}

// ---- Search ---------------------------------------------------------------------------------
let query = '';
let lastSearch = null; // { q, sections }

function renderSearch() {
  $('#where').textContent = 'Search';
  const blocked = needAccount();
  if (blocked) { main.append(blocked); return; }
  // typeNow: a key was typed on the PC keyboard, so the field starts out being typed into (the
  // SDK focuses the [autofocus] element once the old page is gone, and types into a text field
  // whose data-pk-editing is '1').
  const typing = typeNow;
  typeNow = false;
  const input = h('input', {
    type: 'search', id: 'q', placeholder: 'Artists, songs, albums', value: query,
    autofocus: typing, class: typing ? 'pk-editing' : null, dataset: typing ? { pkEditing: '1' } : null,
    oninput: (e) => { query = e.target.value; }, onchange: () => runSearch(),
  });
  const showKbd = !(lastSearch && lastSearch.q === query && query);
  const edit = h('button', { id: 'edit', onclick: () => { lastSearch = null; renderSearchBody(true); } }, 'Edit');
  main.append(h('div', { class: 'search-box' }, input, showKbd ? null : edit), h('div', { id: 'sbody' }));
  renderSearchBody(showKbd, typing);
}

function renderSearchBody(kbd, typing) {
  const body = $('#sbody');
  if (!body) return;
  if (kbd) {
    const b = $('#edit');
    if (b) b.remove();
    body.replaceChildren(h('p', { id: 'khint', class: 'muted small khint' }, keyHint()), keyboard());
    if (typing) return;
    const first = query.trim() ? body.querySelector('.go') : [...body.querySelectorAll('button')].find((b) => b.textContent === 'q');
    if (first) first.setAttribute('autofocus', '');
    return;
  }
  body.replaceChildren(...sectionsView(lastSearch.sections, true, `Nothing found for \u201c${lastSearch.q}\u201d.`));
}

function keyboard() {
  const type = (ch) => () => { query += ch; $('#q').value = query; };
  const rows = ['1234567890', 'qwertyuiop', 'asdfghjkl', 'zxcvbnm'];
  const kb = h('div', { class: 'kbd' }, rows.map((r, ri) => h('div', {},
    [...r].map((c) => h('button', { onclick: type(c) }, c)),
    ri === 3 ? h('button', { 'aria-label': 'Delete', onclick: () => { query = query.slice(0, -1); $('#q').value = query; } }, '\u232b') : null)),
  h('div', {}, h('button', { class: 'wide', onclick: type(' ') }, 'space'), h('button', { class: 'go', onclick: runSearch }, 'Search')));
  return kb;
}

function runSearch() {
  const q = query.trim();
  if (!q) { toast('Type something to search for'); return; }
  const my = token;
  const body = $('#sbody');
  body.replaceChildren(loading(`Searching \u201c${q}\u201d…`));
  remembered.delete(route);
  request('search', { q }).then((r) => {
    if (my !== token) return;
    lastSearch = { q, sections: r.sections };
    query = q;
    render();
  }, (e) => {
    if (my !== token) return;
    body.replaceChildren(failed(String(e.message || e), runSearch));
  });
}

// ---- Typing on the PC keyboard --------------------------------------------------------------
// phone-kit hands the page every key pressed on the PC keyboard. The SDK types them into a text
// field only once it is being typed into (A or Enter on it); on the Search page any key starts
// that, so a search can simply be typed and sent with Enter. Backspace on the Search keys deletes
// a letter instead of leaving the page.
//
// The keyboard also drives the game, the port and overlays such as the MFG menu. While the Search
// keys are up (or the field is typed into), this page says so every second with
// phone.emit('tidal.typing') and the tidal-phone plugin keeps the typing keys from everything but
// the phone. Only the keyboard is taken: the pad still moves the player.
let typeNow = false;     // the next Search render starts typing into the field
let backPending = false; // a 'phone-back' on the Search keys waits to see which key it was

const onSearch = () => route.split('/')[0] === 'search' && !!$('#q');
const searchKeysUp = () => onSearch() && !!main.querySelector('.kbd');
const fieldTyping = () => { const q = $('#q'); return !!q && q.dataset.pkEditing === '1' && document.activeElement === q; };
const keyHint = () => fieldTyping() ? 'Typing \u00b7 Enter searches \u00b7 Esc stops' : 'Type on your keyboard, or pick letters below';
const wantsKeys = () => onSearch() && (fieldTyping() || searchKeysUp());

function startTyping(change) {
  change();
  typeNow = true;
  render();
}

function leaveSearch() {
  // What the SDK does for B: back in history, or out of the app from its first page.
  if (history.length > 1 && sessionStorage.getItem('pk-entry') !== location.href) history.back();
  else phone.close();
}

if (window.phone) {
  const wv = window.chrome && window.chrome.webview;
  // Seen after the SDK's own handler for the same message, so the SDK has already typed a key
  // into a field being typed into, and has already sent 'phone-back' for Backspace/Esc/B.
  if (wv) wv.addEventListener('message', (e) => {
    const m = e.data || {};
    if (m.t !== 'key' && m.t !== 'pad') return;
    if (backPending) {
      backPending = false;
      if (m.t === 'key' && m.vk === 8 && query) startTyping(() => { query = query.slice(0, -1); });
      else leaveSearch();
      return;
    }
    if (m.t !== 'key' || !m.ch || (m.mods & 6) || fieldTyping() || $('dialog[open]') || !onSearch()) return;
    startTyping(() => { query += m.ch; });
  });

  addEventListener('phone-back', (e) => {
    if (!searchKeysUp() || $('dialog[open]')) return;
    e.preventDefault();
    backPending = true;
    setTimeout(() => { if (backPending) { backPending = false; leaveSearch(); } }, 0);
  });

  let sent = false, sentAt = 0;
  setInterval(() => {
    const want = wantsKeys(), now = Date.now();
    if (want !== sent || (want && now - sentAt >= 1000)) {
      phone.emit('tidal.typing', want);
      sent = want;
      sentAt = now;
    }
    const hint = $('#khint');
    if (hint && hint.textContent !== keyHint()) hint.textContent = keyHint();
  }, 250);
  addEventListener('pagehide', () => { if (sent) phone.emit('tidal.typing', false); });
}

// ---- Setup ----------------------------------------------------------------------------------
function renderSetup() {
  $('#where').textContent = 'Account';
  const acc = (state && state.account) || {};
  const redirect = (state && state.auth && state.auth.redirect) || 'http://localhost:47823/callback';
  const box = h('div', { class: 'setup' });
  if (acc.signed_in) {
    box.append(h('h1', {}, 'Connected'), h('p', { class: 'muted' }, `Signed in${acc.user ? ' as ' + acc.user : ''}.`),
      h('button', { autofocus: true, onclick: () => history.back() }, 'Done'));
  } else if (acc.configured) {
    box.append(h('h1', {}, 'Sign in'),
      h('p', { class: 'muted small' }, 'TIDAL\u2019s sign-in page opens in the browser on your PC. Sign in there, then come back to the game.'),
      h('button', { autofocus: true, onclick: () => { send('login'); toast('Sign-in page opened on your PC'); } }, 'Open sign-in on PC'),
      h('p', { class: 'muted small', style: 'margin-top:14px' }, 'Or run \u201cSign in to TIDAL\u201d in the tidal-phone folder.'));
  } else {
    box.append(h('h1', {}, 'Connect TIDAL'),
      h('p', { class: 'muted small' }, 'Your library and search need a free TIDAL developer app of your own. Once, on your PC:'),
      h('ol', {},
        h('li', {}, 'Go to developer.tidal.com, log in with your TIDAL account and create an app in the Dashboard.'),
        h('li', {}, 'Add this redirect URI: ', h('code', {}, redirect)),
        h('li', {}, 'Copy the Client ID and Client Secret into ', h('code', {}, 'tidal-phone\\config.json')),
        h('li', {}, 'Run \u201cSign in to TIDAL\u201d in that folder.')),
      h('p', { class: 'muted small' }, 'Play, pause, skip and Now Playing work without it.'),
      h('button', { autofocus: true, onclick: () => history.back() }, 'OK'));
  }
  main.append(box);
}

// ---- mini player and the clock --------------------------------------------------------------
function renderMini() {
  const mini = $('#mini');
  const n = np();
  const show = !!n && route.split('/')[0] !== 'now';
  mini.hidden = !show;
  if (!show) return;
  const sig = JSON.stringify([n.title, n.artist, playing(), npArt(n).length]);
  if (mini.dataset.sig === sig) return;
  mini.dataset.sig = sig;
  const hadFocus = mini.contains(document.querySelector('.pk-focus'));
  mini.replaceChildren(
    h('button', { class: 'open', onclick: () => go('now') }, cover(npArt(n), 'np-art'),
      h('span', { class: 't' }, h('span', { class: 'line1' }, n.title || 'Unknown track'), h('span', { class: 'line2' }, n.artist))),
    h('button', { class: 'ctl', 'aria-label': 'Play or pause', onclick: () => transport('toggle'), html: playing() ? ICON.pause : ICON.play }));
  if (hadFocus) mini.querySelector('.ctl').setAttribute('autofocus', '');
}

function refreshCovers() {
  const card = $('#npcard');
  if (card) {
    const n = np();
    const old = card.querySelector('.np-art');
    const fresh = cover(npArt(n), 'np-art');
    if (old && (old.tagName !== fresh.tagName || old.getAttribute('src') !== fresh.getAttribute('src'))) old.replaceWith(fresh);
  }
  const mini = $('#mini');
  if (mini) mini.dataset.sig = '';
}

let lastCardSig = '';
function onState() {
  const dot = $('#dot');
  const ok = alive();
  dot.className = !ok ? 'bad' : state.tidal && state.tidal.running ? 'ok' : 'warn';
  dot.title = !ok ? 'helper not running' : state.tidal && state.tidal.running ? 'TIDAL open' : 'TIDAL closed';
  if (ok && state.msg && state.msg.at !== lastMsgAt) {
    lastMsgAt = state.msg.at;
    toast(state.msg.text);
  }
  const name = route.split('/')[0];
  if (main.querySelector('[data-blocked]') && accountReady()) { render(); return; }
  if (name === 'now') nowTick();
  if (name === '') {
    homeStatus();
    const n = np();
    const sig = JSON.stringify(n ? [n.title, n.artist, n.status, npArt(n).length] : null);
    if (sig !== lastCardSig) {
      lastCardSig = sig;
      const card = $('#npcard');
      if (card) {
        const t = card.querySelector('.t');
        t.children[0].textContent = n ? (n.status === 'playing' ? 'Now playing' : 'Paused') : 'TIDAL';
        t.children[1].textContent = n ? n.title || 'Unknown track' : 'Nothing playing';
        t.children[2].textContent = n ? n.artist : 'Pick something below';
        refreshCovers();
      }
    }
  }
  renderMini();
}

// X: play / pause anywhere. Y: Now Playing.
if (window.phone) {
  phone.on('pad', (b, repeat) => {
    if (repeat) return;
    if (b === 'x') transport('toggle');
    else if (b === 'y' && route.split('/')[0] !== 'now') go('now');
  });
}

// ---- preview (a plain browser, no phone): sample data so the screens can be checked ----------
function previewIO() {
  const params = previewParams();
  const t0 = Date.now();
  const files = {};
  const sample = (kind, n) => Array.from({ length: n }, (_, i) => ({
    kind, id: String(1000 + i),
    title: ['Midnight City', 'Ocean Drive', 'Vice Nights', 'Leonida Sunset', 'Neon Palms', 'Keys After Dark'][i % 6] + (kind === 'track' ? '' : ` ${i + 1}`),
    sub: kind === 'artist' ? 'Artist' : ['M83', 'Duke Dumont', 'The Weeknd', 'Kavinsky', 'Daft Punk'][i % 5], explicit: i % 4 === 1,
  }));
  const st = {
    v: 1, now: Date.now(), tidal: { running: params.get('tidal') !== '0' },
    account: { configured: params.get('acc') !== '0', signed_in: params.get('acc') !== '0' && params.get('acc') !== '1', user: 'player', country: 'US' },
    auth: { redirect: 'http://localhost:47823/callback' }, resp: 0, msg: null,
    np: params.get('np') === '0' ? { present: false } : {
      present: true, title: 'Blinding Lights', artist: 'The Weeknd', album: 'After Hours', status: 'playing',
      position_ms: 61000, duration_ms: 200000, at_ms: t0, shuffle: true, repeat: 'list', art: 'k1',
    },
  };
  files.art = 'k1\ndata:image/svg+xml,' + encodeURIComponent("<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 10 10'><defs><linearGradient id='g' x1='0' y1='0' x2='1' y2='1'><stop offset='0' stop-color='%23e0245e'/><stop offset='1' stop-color='%23311b92'/></linearGradient></defs><rect width='10' height='10' fill='url(%23g)'/></svg>".replace(/%23/g, '#'));
  return {
    read: async (name) => {
      if (name === 'state') { st.now = Date.now(); return JSON.stringify(st); }
      return files[name] || null;
    },
    append: async (name, text) => {
      const c = JSON.parse(text);
      setTimeout(() => {
        let r = null;
        if (c.op === 'list') r = { sections: [{ title: c.what, rows: sample({ playlists: 'playlist', mixes: 'mix', albums: 'album', artists: 'artist', tracks: 'track' }[c.what], 14) }] };
        if (c.op === 'search') r = { sections: [{ title: 'Top results', rows: sample('artist', 1).concat(sample('track', 2)) }, { title: 'Tracks', rows: sample('track', 6) }, { title: 'Albums', rows: sample('album', 4) }] };
        if (c.op === 'toggle') st.np.status = st.np.status === 'playing' ? 'paused' : 'playing';
        if (r) { files.resp = JSON.stringify(Object.assign({ id: c.id, ok: true }, r)); st.resp = c.id; }
      }, 300);
      return true;
    },
  };
}

// ---- start ----------------------------------------------------------------------------------
(function start() {
  const p = previewParams().get('route');
  if (!window.phone) {
    // Preview: phone-kit's own base style, and show which element would have focus.
    const showErr = (m) => document.body.insertAdjacentHTML('beforeend', `<pre style="position:fixed;left:0;right:0;top:0;margin:0;background:#300;color:#f88;white-space:pre-wrap;z-index:9;font-size:10px">${m}</pre>`);
    window.addEventListener('error', (e) => showErr(`${e.message} @${e.lineno}:${e.colno}`));
    window.addEventListener('unhandledrejection', (e) => showErr(`rejection: ${e.reason && (e.reason.stack || e.reason)}`));
    const link = document.createElement('link');
    link.rel = 'stylesheet';
    link.href = '../../sdk/phone-kit.css';
    document.head.prepend(link);
    new MutationObserver(() => {
      if (document.querySelector('.pk-focus')) return;
      const el = document.querySelector('dialog[open] [autofocus]') || document.querySelector('[autofocus]');
      if (el) el.classList.add('pk-focus');
    }).observe(document.body, { childList: true, subtree: true });
  }
  if (!window.phone && p) history.replaceState(null, '', '#' + p);
  if (!window.phone && previewParams().get('q')) {
    query = previewParams().get('q');
  }
  poll();
  Promise.race([firstState, new Promise((r) => setTimeout(r, 1500))]).then(() => {
    render();
    send('hello').catch(() => {});
    if (!window.phone && previewParams().get('auto')) runSearch();
  });
  setInterval(() => { if (route.split('/')[0] === 'now') nowTick(); }, 1000);
})();

// Preview options: ?a=1&b=2, or ?a=1|b=2 (the browser's command line cuts at '&').
function previewParams() {
  return new URLSearchParams(location.search.slice(1).split('|').join('&'));
}
