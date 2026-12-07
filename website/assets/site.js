/* FaveShare website — shared behaviour: icons, theme, menu, reveal, tabs, FAQ filter, live demo. */
(function () {
  'use strict';
  document.documentElement.classList.remove('no-js');

  /* ---------- scenario videos: play while on screen, unless Reduce Motion is on ---------- */
  var vids = document.querySelectorAll('video[data-autoplay]');
  if (vids.length && 'IntersectionObserver' in window && !matchMedia('(prefers-reduced-motion: reduce)').matches) {
    var play = function (v) { if (v.onScreen && !v.stopped && !document.hidden) { var p = v.play(); if (p) p.catch(function () {}); } };
    var vio = new IntersectionObserver(function (es) {
      es.forEach(function (e) { e.target.onScreen = e.isIntersecting; if (e.isIntersecting) play(e.target); else e.target.pause(); });
    }, { threshold: .5 });
    vids.forEach(function (v) {
      /* a visitor who pauses a video doesn't want it to start again by itself */
      var used = -1e4, mark = function () { used = performance.now(); };
      v.addEventListener('pointerdown', mark); v.addEventListener('click', mark); v.addEventListener('keydown', mark);
      v.addEventListener('pause', function () { if (performance.now() - used < 800) v.stopped = true; });
      v.addEventListener('play', function () { v.stopped = false; });
      vio.observe(v);
    });
    document.addEventListener('visibilitychange', function () { vids.forEach(play); });
  }

  /* ---------- icon sprite ---------- */
  var P = {
    star: '<path d="M12 3.5l2.6 5.3 5.9.9-4.3 4.1 1 5.8L12 16.9l-5.2 2.7 1-5.8-4.3-4.1 5.9-.9z"/>',
    check: '<path d="M5 12.5l4.5 4.5L19 7.5"/>',
    clock: '<circle cx="12" cy="12" r="8.5"/><path d="M12 7.5V12l3 2"/>',
    pocket: '<path d="M5 5h14v7a7 7 0 0 1-14 0z"/><path d="M9 10l3 3 3-3"/>',
    wifi: '<path d="M2.5 9a14 14 0 0 1 19 0"/><path d="M5.5 12.5a9.5 9.5 0 0 1 13 0"/><path d="M8.7 16a4.6 4.6 0 0 1 6.6 0"/><circle cx="12" cy="19.3" r=".6"/>',
    wifioff: '<path d="M3 3l18 18"/><path d="M8.7 16a4.6 4.6 0 0 1 6.6 0"/><path d="M5.5 12.5a9.5 9.5 0 0 1 4.2-2.3"/><path d="M2.5 9a14 14 0 0 1 4-2.6"/><path d="M14.5 10.4a9.5 9.5 0 0 1 4 2.1"/><path d="M11 5.1A14 14 0 0 1 21.5 9"/>',
    lock: '<rect x="5" y="10.5" width="14" height="10" rx="2.5"/><path d="M8 10.5V8a4 4 0 0 1 8 0v2.5"/>',
    shield: '<path d="M12 3l7.5 3v5.5c0 4.6-3.2 8.2-7.5 9.5-4.3-1.3-7.5-4.9-7.5-9.5V6z"/><path d="M9 12l2.2 2.2L15.5 10"/>',
    laptop: '<rect x="4.5" y="5" width="15" height="10.5" rx="1.8"/><path d="M2.5 19h19"/>',
    phone: '<rect x="7" y="2.5" width="10" height="19" rx="2.5"/><path d="M11 18.5h2"/>',
    devices: '<rect x="2.5" y="5" width="13" height="9.5" rx="1.6"/><path d="M1.5 18h11"/><rect x="16" y="8" width="6" height="12" rx="1.6"/>',
    text: '<path d="M5 6.5h14M5 11h14M5 15.5h9"/>',
    link: '<path d="M10 14a4.5 4.5 0 0 0 6.4 0l3-3A4.5 4.5 0 0 0 13 4.6l-1.2 1.2"/><path d="M14 10a4.5 4.5 0 0 0-6.4 0l-3 3a4.5 4.5 0 0 0 6.4 6.4l1.2-1.2"/>',
    image: '<rect x="3.5" y="4.5" width="17" height="15" rx="2.5"/><circle cx="9" cy="10" r="1.8"/><path d="M20.5 15.5l-5-5-9 9"/>',
    video: '<rect x="3" y="5.5" width="13" height="13" rx="2.5"/><path d="M16 10.5l5-3v9l-5-3z"/>',
    file: '<path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8z"/><path d="M14 3v5h5"/>',
    code: '<path d="M8.5 8L4.5 12l4 4M15.5 8l4 4-4 4M13.5 5.5l-3 13"/>',
    search: '<circle cx="11" cy="11" r="6.5"/><path d="M20 20l-4.3-4.3"/>',
    folder: '<path d="M3.5 7.5a2 2 0 0 1 2-2h4l2 2.5h7a2 2 0 0 1 2 2v7.5a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2z"/>',
    trash: '<path d="M4.5 7h15M9.5 7V4.5h5V7M6.5 7l1 13h9l1-13"/>',
    restore: '<path d="M4 12a8 8 0 1 0 2.4-5.7"/><path d="M4 4.5v4h4"/>',
    download: '<path d="M12 4v11M7.5 10.5L12 15l4.5-4.5M5 19.5h14"/>',
    share: '<path d="M12 3.5v11M8 7.5l4-4 4 4"/><path d="M6 11.5H5.5v8.5h13v-8.5H18"/>',
    copy: '<rect x="8.5" y="8.5" width="11.5" height="11.5" rx="2.5"/><path d="M15.5 8.5V6a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v7.5a2 2 0 0 0 2 2h2.5"/>',
    bolt: '<path d="M13 2.5L5 13.5h6l-1 8 8-11h-6z"/>',
    keyboard: '<rect x="2.5" y="6" width="19" height="12" rx="2.5"/><path d="M6.5 10h.01M10 10h.01M13.5 10h.01M17 10h.01M8 14h8"/>',
    menu: '<path d="M4 7h16M4 12h16M4 17h16"/>',
    x: '<path d="M6 6l12 12M18 6L6 18"/>',
    plus: '<path d="M12 5v14M5 12h14"/>',
    sun: '<circle cx="12" cy="12" r="4"/><path d="M12 2.5v2M12 19.5v2M4.6 4.6l1.4 1.4M18 18l1.4 1.4M2.5 12h2M19.5 12h2M4.6 19.4L6 18M18 6l1.4-1.4"/>',
    moon: '<path d="M20 14.5A8.5 8.5 0 0 1 9.5 4a8.5 8.5 0 1 0 10.5 10.5z"/>',
    arrow: '<path d="M5 12h14M13 6l6 6-6 6"/>',
    pin: '<path d="M9 3.5h6M10 3.5v6l-3 4h10l-3-4v-6M12 13.5V21"/>',
    globe: '<circle cx="12" cy="12" r="8.5"/><path d="M3.5 12h17M12 3.5c2.3 2.4 3.5 5.2 3.5 8.5s-1.2 6.1-3.5 8.5c-2.3-2.4-3.5-5.2-3.5-8.5S9.7 5.9 12 3.5z"/>',
    key: '<circle cx="8" cy="15" r="4.5"/><path d="M11.2 11.8L20 3M16.5 6.5l2.5 2.5M14 9l2 2"/>',
    refresh: '<path d="M20 12a8 8 0 0 1-14.3 4.9M4 12a8 8 0 0 1 14.3-4.9"/><path d="M18.5 3v4.3h-4.3M5.5 21v-4.3h4.3"/>',
    cloudoff: '<path d="M3 3l18 18"/><path d="M8.5 6.4A6 6 0 0 1 17.6 10 4 4 0 0 1 20 17"/><path d="M17 18.5H7a4.5 4.5 0 0 1-1.3-8.8"/>',
    layers: '<path d="M12 3.5l8.5 4.5-8.5 4.5L3.5 8z"/><path d="M3.5 12.5l8.5 4.5 8.5-4.5"/><path d="M3.5 16.5L12 21l8.5-4.5"/>',
    hand: '<path d="M8 13V5.5a1.5 1.5 0 0 1 3 0V11M11 10.5V4a1.5 1.5 0 0 1 3 0v6.5M14 10.5V6a1.5 1.5 0 0 1 3 0v7.5a7 7 0 0 1-7 7h-.5a6 6 0 0 1-5-2.7L2.8 14a1.5 1.5 0 0 1 2.4-1.8L8 15"/>',
    eye: '<path d="M2.5 12S6 5.5 12 5.5 21.5 12 21.5 12 18 18.5 12 18.5 2.5 12 2.5 12z"/><circle cx="12" cy="12" r="2.8"/>',
    eyeoff: '<path d="M3 3l18 18"/><path d="M10.6 6.6A9 9 0 0 1 12 6.5c6 0 9.5 5.5 9.5 5.5a16 16 0 0 1-2.6 3.3M6.6 6.6C4 8.3 2.5 12 2.5 12S6 18.5 12 18.5a9 9 0 0 0 4-.9"/>',
    split: '<path d="M6 3.5v6a4 4 0 0 0 4 4h4a4 4 0 0 1 4 4v3M18 3.5v6a4 4 0 0 1-4 4"/>',
    gauge: '<path d="M4 17a8.5 8.5 0 1 1 16 0"/><path d="M12 13.5l4-4"/>',
    stack: '<rect x="4" y="4" width="16" height="5" rx="1.8"/><rect x="4" y="11" width="16" height="5" rx="1.8"/><path d="M7 20h10"/>',
    paste: '<rect x="5" y="4.5" width="14" height="16.5" rx="2.5"/><path d="M9 4.5V3h6v1.5M9 11h6M9 15h4"/>',
    menubar: '<rect x="3" y="4" width="18" height="16" rx="2.5"/><path d="M3 8h18M15.5 6h2"/>',
    power: '<path d="M12 3v8"/><path d="M6.4 6.6a8 8 0 1 0 11.2 0"/>',
    help: '<circle cx="12" cy="12" r="8.5"/><path d="M9.6 9.5a2.5 2.5 0 0 1 4.8.9c0 1.7-2.4 2.1-2.4 3.6M12 17h.01"/>',
    android: '<path d="M6 17V11a6 6 0 0 1 12 0v6a1.5 1.5 0 0 1-1.5 1.5h-9A1.5 1.5 0 0 1 6 17z"/><path d="M6 12.5h12M8 5l-1.5-2M16 5l1.5-2"/><circle cx="9.5" cy="9.3" r=".5"/><circle cx="14.5" cy="9.3" r=".5"/>',
    windows: '<rect x="3.5" y="3.5" width="7.5" height="7.5" rx="1"/><rect x="13" y="3.5" width="7.5" height="7.5" rx="1"/><rect x="3.5" y="13" width="7.5" height="7.5" rx="1"/><rect x="13" y="13" width="7.5" height="7.5" rx="1"/>',
    apple: '<path d="M15.5 3.5c-1 .1-2.2.8-2.8 1.6-.6.7-1 1.8-.9 2.8 1.1.1 2.2-.6 2.8-1.4.6-.8 1-1.9.9-3zM18.6 16.6c-.5 1.1-.8 1.6-1.4 2.6-.9 1.4-2.2 3.1-3.8 3.1-1.4 0-1.8-.9-3.7-.9s-2.4.9-3.8.9c-1.6 0-2.8-1.6-3.7-3C.3 15.6 0 11 1.5 8.6 2.6 6.9 4.3 6 5.9 6c1.6 0 2.7.9 4 .9 1.3 0 2.1-.9 4-.9 1.4 0 2.9.8 4 2.1-3.5 1.9-2.9 6.9.7 8.5z"/>'
  };
  var sprite = '<svg xmlns="http://www.w3.org/2000/svg" style="display:none" aria-hidden="true">';
  Object.keys(P).forEach(function (k) { sprite += '<symbol id="i-' + k + '" viewBox="0 0 24 24">' + P[k] + '</symbol>'; });
  sprite += '</svg>';
  document.body.insertAdjacentHTML('afterbegin', sprite);
  function ic(name, cls) { return '<svg class="ic ' + (cls || '') + '" aria-hidden="true"><use href="#i-' + name + '"/></svg>'; }

  /* ---------- illustrations: honour Reduce Motion (drop the travelling SMIL parts, keep the scene) ---------- */
  if (window.matchMedia && matchMedia('(prefers-reduced-motion: reduce)').matches) {
    document.querySelectorAll('.ill animate, .ill animateMotion').forEach(function (a) {
      var g = a.parentNode; if (!g) return;
      if (g.hasAttribute('data-keep')) { g.removeChild(a); g.setAttribute('opacity', '1'); return; }
      if (g.parentNode) g.parentNode.removeChild(g);
    });
  }

  /* ---------- theme ---------- */
  var root = document.documentElement;
  function store(k, v) { try { if (v === undefined) return localStorage.getItem(k); localStorage.setItem(k, v); } catch (e) { return null; } }
  var saved = store('lp-theme');
  if (saved === 'light' || saved === 'dark') root.setAttribute('data-theme', saved);
  var themeBtn = document.querySelector('.theme-btn');
  if (themeBtn) themeBtn.addEventListener('click', function () {
    var cur = root.getAttribute('data-theme') || (matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light');
    var next = cur === 'dark' ? 'light' : 'dark';
    root.setAttribute('data-theme', next);
    store('lp-theme', next);
  });

  /* ---------- header ---------- */
  var head = document.querySelector('.site-head');
  function onScroll() { if (head) head.classList.toggle('scrolled', window.scrollY > 8); }
  window.addEventListener('scroll', onScroll, { passive: true }); onScroll();
  var menuBtn = document.querySelector('.menu-btn'), nav = document.querySelector('.nav');
  function setMenu(open) {
    nav.classList.toggle('open', open);
    menuBtn.setAttribute('aria-expanded', open ? 'true' : 'false');
    menuBtn.querySelector('use').setAttribute('href', open ? '#i-x' : '#i-menu');
  }
  if (menuBtn && nav) {
    menuBtn.addEventListener('click', function () { setMenu(!nav.classList.contains('open')); });
    nav.addEventListener('click', function (e) { if (e.target.closest('a')) setMenu(false); });
    document.addEventListener('keydown', function (e) { if (e.key === 'Escape' && nav.classList.contains('open')) { setMenu(false); menuBtn.focus(); } });
  }

  /* ---------- reveal ---------- */
  var els = document.querySelectorAll('.reveal');
  if ('IntersectionObserver' in window) {
    var io = new IntersectionObserver(function (entries) {
      entries.forEach(function (e) { if (e.isIntersecting) { e.target.classList.add('in'); io.unobserve(e.target); } });
    }, { rootMargin: '0px 0px -8% 0px' });
    els.forEach(function (el) { io.observe(el); });
  } else { els.forEach(function (el) { el.classList.add('in'); }); }

  /* ---------- store links: flip `live` (and set `url`) here when a store opens ----------
     Markup: <a data-store="play|windows" aria-disabled="true">…<span data-soon> · Coming soon</span></a> */
  var STORES = {
    play: { live: false, url: 'https://play.google.com/store/apps/details?id=com.localpocket.android' },
    windows: { live: true, url: '/downloads/FaveShare-1.2.4.msi?v=125', download: true }
  };
  document.querySelectorAll('[data-store]').forEach(function (a) {
    var st = STORES[a.getAttribute('data-store')];
    if (!st || !st.live) return;
    a.setAttribute('href', st.url);
    if (st.download) a.setAttribute('download', '');
    a.removeAttribute('aria-disabled'); a.removeAttribute('tabindex');
    a.querySelectorAll('[data-soon]').forEach(function (x) { x.remove(); });
  });

  /* ---------- tabs ---------- */
  document.querySelectorAll('[role="tablist"]').forEach(function (list) {
    var tabs = Array.prototype.slice.call(list.querySelectorAll('[role="tab"]'));
    function select(t, focus) {
      tabs.forEach(function (x) {
        var on = x === t;
        x.setAttribute('aria-selected', on ? 'true' : 'false');
        x.tabIndex = on ? 0 : -1;
        var p = document.getElementById(x.getAttribute('aria-controls'));
        if (p) p.hidden = !on;
      });
      if (focus) t.focus();
    }
    tabs.forEach(function (t, i) {
      t.addEventListener('click', function () { select(t); });
      t.addEventListener('keydown', function (e) {
        if (e.key === 'ArrowRight' || e.key === 'ArrowLeft') {
          e.preventDefault();
          select(tabs[(i + (e.key === 'ArrowRight' ? 1 : tabs.length - 1)) % tabs.length], true);
        }
      });
    });
  });

  /* ---------- language menu ---------- */
  var langMenu = document.querySelector('.lang-menu');
  if (langMenu) {
    document.addEventListener('click', function (e) { if (langMenu.open && !langMenu.contains(e.target)) langMenu.open = false; });
    document.addEventListener('keydown', function (e) { if (e.key === 'Escape' && langMenu.open) { langMenu.open = false; langMenu.querySelector('summary').focus(); } });
  }

  /* ---------- FAQ filter ---------- */
  var q = document.getElementById('faq-search');
  if (q) {
    var items = Array.prototype.slice.call(document.querySelectorAll('.faq details'));
    var groups = Array.prototype.slice.call(document.querySelectorAll('.faq-group'));
    var none = document.querySelector('.no-hits');
    var norm = function (s) { return s.toLowerCase().replace(/[\s\-‐–—·]+/g, ''); };
    var texts = items.map(function (d) { return norm(d.textContent); });
    q.addEventListener('input', function () {
      var term = norm(q.value), hits = 0;
      items.forEach(function (d, i) {
        var match = !term || texts[i].indexOf(term) !== -1;
        d.style.display = match ? '' : 'none';
        if (term && match) d.open = true;
        if (!term) d.open = false;
        if (match) hits++;
      });
      groups.forEach(function (g) {
        var any = Array.prototype.some.call(g.querySelectorAll('details'), function (d) { return d.style.display !== 'none'; });
        g.style.display = any ? '' : 'none';
      });
      if (none) none.style.display = hits ? 'none' : 'block';
    });
  }
  function openHash() {
    if (!location.hash) return;
    var t; try { t = document.querySelector(location.hash); } catch (e) { return; }
    if (t && t.tagName === 'DETAILS') { t.open = true; t.scrollIntoView(); }
  }
  openHash(); window.addEventListener('hashchange', openHash);

  /* A link into a hidden tab panel (apps.html#iphone, #setup…) switches to that tab first. */
  function revealHash() {
    if (!location.hash) return;
    var t; try { t = document.querySelector(location.hash); } catch (e) { return; }
    if (!t) return;
    var panel = t.closest('[role="tabpanel"]');
    if (!panel) return;
    var tab = document.querySelector('[role="tab"][aria-controls="' + panel.id + '"]');
    if (tab && tab.getAttribute('aria-selected') !== 'true') tab.click();
    if (t !== panel) setTimeout(function () { t.scrollIntoView({ block: 'start' }); }, 0);
  }
  revealHash(); window.addEventListener('hashchange', revealHash);

  /* ---------- form-fill demo (home) ---------- */
  document.querySelectorAll('[data-formfill]').forEach(function (card) {
    var fields = Array.prototype.slice.call(card.querySelectorAll('[data-field]'));
    var snips = Array.prototype.slice.call(card.querySelectorAll('[data-snip]'));
    var note = card.querySelector('.ff-note');
    function next() { return fields.filter(function (f) { return !f.textContent; })[0]; }
    function mark() { fields.forEach(function (f) { f.classList.toggle('next', f === next()); }); }
    snips.forEach(function (b, i) {
      b.addEventListener('click', function () {
        var f = fields[i]; if (!f || f.textContent) return;
        f.textContent = b.dataset.snip; f.classList.add('done'); f.classList.toggle('img', b.hasAttribute('data-img')); b.classList.add('used');
        note.textContent = next() ? card.dataset.msgPaste.replace('{v}', b.dataset.snip) : card.dataset.msgDone;
        mark();
      });
    });
    var reset = card.querySelector('.ff-reset');
    if (reset) reset.addEventListener('click', function () {
      fields.forEach(function (f) { f.textContent = ''; f.classList.remove('done', 'img'); });
      snips.forEach(function (b) { b.classList.remove('used'); });
      note.textContent = card.dataset.msgStart; mark();
    });
    mark();
  });

  /* ---------- live demo (home) ---------- */
  var demo = document.getElementById('demo');
  if (!demo) return;
  var macList = demo.querySelector('[data-mac-list]');
  var phList = demo.querySelector('[data-phone-list]');
  var wire = demo.querySelector('.wire');
  var wireChip = demo.querySelector('.wire-chip');
  var wireNote = demo.querySelector('.wire-note');
  var phPill = demo.querySelector('[data-phone-pill]');
  var macPill = demo.querySelector('[data-mac-pill]');
  var log = demo.querySelector('.demo-log');
  var wifiBtn = demo.querySelector('[data-act="wifi"]');
  var online = true, queue = [], seq = 0, lastClip = null;
  var reduce = matchMedia('(prefers-reduced-motion: reduce)').matches;

  /* Demo text per page language: en, zh-Hans, zh-Hant. */
  /* In Chinese text, put a space before Latin app names (WhatsApp) but not Chinese ones (微信). */
  function sp(app) { return /^[A-Za-z]/.test(app) ? ' ' + app : app; }  // always followed by full-width punctuation here
  var lang = (document.documentElement.lang || 'en').toLowerCase();
  var L = lang.indexOf('zh-hant') === 0 ? 'hant' : lang.indexOf('zh') === 0 ? 'hans' : 'en';
  var T = {
    en: {
      history: 'History', saved: 'Saved', synced: 'Synced', sending: 'Sending…', waiting: 'Waiting for Wi-Fi',
      leave: 'iPhone leaves Wi-Fi', back: 'iPhone back on Wi-Fi', same: 'Same Wi-Fi', away: 'Waiting for Wi-Fi',
      noteOn: 'Encrypted, device to device', noteOff: 'The iPhone never syncs on mobile data',
      phOn: 'Synced', phOff: 'Off Wi-Fi', macOn: 'iPhone nearby', macOff: 'iPhone away',
      mCopy: 'Copied on the Mac. Open FaveShare on the iPhone and it’s on the clipboard there, ready to paste.', mCopyOff: 'Copied on the Mac. The iPhone gets it when it’s back on Wi-Fi.',
      tMac: 'Photo from iPhone · copied, ready to paste', tPhone: 'Copied on your Mac · ready to paste', mSend: 'Shared on the iPhone, already on the Mac’s clipboard. Press ⌘V anywhere.', mSendOff: 'Sending needs both on the same Wi-Fi. Bring the iPhone back, then send again.', photo: ['First day at school.jpg', 'From iPhone · 2.4 MB'],
      mStar: 'Starred → a Favorite. Encrypted over your Wi-Fi, it is on the iPhone now.',
      mNote: 'Saved on the iPhone, arrived on the Mac. No account, no cloud.',
      mVideo: 'Big files show up on the iPhone right away, with a thumbnail. The 486 MB download happens only when you open it.',
      mQueuedMac: 'Saved on the Mac. It waits and catches up as soon as the iPhone is back on Wi-Fi.',
      mQueuedPhone: 'Saved on the iPhone. It waits and catches up as soon as the iPhone is back on Wi-Fi.',
      mBack: 'Back on Wi-Fi. Everything is up to date.',
      mLeft: 'The iPhone left Wi-Fi. Keep saving on either device — nothing is lost.',
      mPick: 'Pick an app. FaveShare hands over the original — you choose the chat and press send there.',
      mShared: function (app, t) { return '“' + t + '” is in ' + app + ', straight from the iPhone. Saved once, shared in two taps.'; },
      mSharedBig: function (app) { return 'The 486 MB video downloaded from the Mac over Wi-Fi first, then went to ' + app + ' — the original, not a thumbnail.'; },
      mNeedMac: 'This video is still on the Mac. Back on Wi-Fi, it downloads in a moment — or mark it Keep offline beforehand.',
      downloaded: 'On iPhone',
      video: function (n) { return { t: 'Family trip ' + n + '.mp4', s: 'Video · 4:12 · 486 MB' }; },
      copies: [
        ['text', 'Wei · Known Traveler no.', '•••• 9917'],
        ['image', 'Insurance card (front).jpg', 'Image · 0.6 MB'],
        ['link', 'Soccer club sign-up', 'https://club.example/register'],
        ['text', 'Pediatrician: Dr. Patel', '555-0142 · Elm St Clinic'],
        ['text', '王小雨 身份证号', '3101 •••• •••• 0618']
      ],
      notes: [
        ['image', 'Immunization record.jpg', 'Image · 1.2 MB'],
        ['text', 'Lily · allergies', 'Peanuts · carries an EpiPen'],
        ['image', 'Car insurance card.jpg', 'Image · 0.5 MB']
      ]
    },
    hans: {
      history: '历史记录', saved: '已收藏', synced: '已同步', sending: '发送中…', waiting: '等待 Wi-Fi',
      leave: 'iPhone 离开 Wi-Fi', back: 'iPhone 回到 Wi-Fi', same: '同一 Wi-Fi', away: '等待 Wi-Fi',
      noteOn: '设备之间直连，端到端加密', noteOff: 'iPhone 从不使用移动数据同步',
      phOn: '已同步', phOff: '未连 Wi-Fi', macOn: 'iPhone 在附近', macOff: 'iPhone 不在附近',
      mCopy: '在 Mac 上复制了。在 iPhone 上打开 FaveShare，它就在剪贴板上，可以直接粘贴。', mCopyOff: '在 Mac 上复制了。iPhone 回到 Wi-Fi 后就能收到。',
      tMac: '来自 iPhone 的照片 · 已复制，可以粘贴', tPhone: '已在 Mac 上复制 · 可以粘贴', mSend: '在 iPhone 上分享，已经在 Mac 的剪贴板上了。在哪儿都可以按 ⌘V。', mSendOff: '发送需要两台设备在同一个 Wi-Fi。让 iPhone 回到 Wi-Fi 再发一次。', photo: ['开学第一天.jpg', '来自 iPhone · 2.4 MB'],
      mStar: '点了星标，就成了收藏。经由你的 Wi-Fi 加密传送，现在 iPhone 上也有了。',
      mNote: '在 iPhone 上保存，Mac 上就收到了。不用账号，不经云端。',
      mVideo: '大文件会立刻出现在 iPhone 上，带缩略图。486 MB 的内容只在你打开时才下载。',
      mQueuedMac: '已在 Mac 上保存。等 iPhone 回到 Wi-Fi，就会自动补上。',
      mQueuedPhone: '已在 iPhone 上保存。等 iPhone 回到 Wi-Fi，就会自动补上。',
      mBack: '回到 Wi-Fi 了，一切都是最新的。',
      mLeft: 'iPhone 离开了 Wi-Fi。两台设备照常保存，什么都不会丢。',
      mPick: '选一个 App。FaveShare 交出的是原文件——在那个 App 里选好聊天、点发送即可。',
      mShared: function (app, t) { return '“' + t + '”已发到' + sp(app) + '，直接从 iPhone 分享。保存一次，两下就能分享。'; },
      mSharedBig: function (app) { return '这个 486 MB 的视频先通过 Wi-Fi 从 Mac 下载，再交给' + sp(app) + '——是原文件，不是缩略图。'; },
      mNeedMac: '这个视频还在 Mac 上。回到 Wi-Fi 后马上就能下载——也可以提前打开“离线保留”。',
      downloaded: '已在 iPhone',
      video: function (n) { return { t: '暑假旅行 ' + n + '.mp4', s: '视频 · 4:12 · 486 MB' }; },
      copies: [
        ['text', '王伟 · 护照号', '•••• 7730 · 2031 年到期'],
        ['image', '小雨 · 医保卡.jpg', '图片 · 0.6 MB'],
        ['link', '疫苗预约小程序', 'https://vaccine.example/book'],
        ['text', '家庭住址', '港口路 88 号 12 室'],
        ['text', 'Lily · passport no.', '•••• 4821 · Aug 2030']
      ],
      notes: [
        ['image', '疫苗接种记录.jpg', '图片 · 1.2 MB'],
        ['text', '小雨 · 过敏史', '无'],
        ['image', '行驶证.jpg', '图片 · 0.5 MB']
      ]
    },
    hant: {
      history: '歷史記錄', saved: '已收藏', synced: '已同步', sending: '傳送中…', waiting: '等待 Wi-Fi',
      leave: 'iPhone 離開 Wi-Fi', back: 'iPhone 回到 Wi-Fi', same: '同一 Wi-Fi', away: '等待 Wi-Fi',
      noteOn: '裝置之間直連，端對端加密', noteOff: 'iPhone 絕不使用行動數據同步',
      phOn: '已同步', phOff: '未連 Wi-Fi', macOn: 'iPhone 在附近', macOff: 'iPhone 不在附近',
      mCopy: '在 Mac 上複製了。在 iPhone 上打開 FaveShare，它就在剪貼簿上，可以直接貼上。', mCopyOff: '在 Mac 上複製了。iPhone 回到 Wi-Fi 後就能收到。',
      tMac: '來自 iPhone 的照片 · 已拷貝，可以貼上', tPhone: '已在 Mac 上複製 · 可以貼上', mSend: '在 iPhone 上分享，已經在 Mac 的剪貼簿上了。在哪兒都可以按 ⌘V。', mSendOff: '傳送需要兩台裝置在同一個 Wi-Fi。讓 iPhone 回到 Wi-Fi 再傳一次。', photo: ['開學第一天.jpg', '來自 iPhone · 2.4 MB'],
      mStar: '點了星號，就成了收藏。透過你的 Wi-Fi 加密傳送，現在 iPhone 上也有了。',
      mNote: '在 iPhone 上儲存，Mac 上就收到了。不用帳號，不經雲端。',
      mVideo: '大型檔案會立刻出現在 iPhone 上，附縮圖。486 MB 的內容只在你打開時才下載。',
      mQueuedMac: '已在 Mac 上儲存。等 iPhone 回到 Wi-Fi，就會自動補上。',
      mQueuedPhone: '已在 iPhone 上儲存。等 iPhone 回到 Wi-Fi，就會自動補上。',
      mBack: '回到 Wi-Fi 了，一切都是最新的。',
      mLeft: 'iPhone 離開了 Wi-Fi。兩台裝置照常儲存，什麼都不會遺失。',
      mPick: '選一個 App。FaveShare 交出的是原始檔案——在那個 App 裡選好聊天、點傳送即可。',
      mShared: function (app, t) { return '「' + t + '」已傳到' + sp(app) + '，直接從 iPhone 分享。儲存一次，兩下就能分享。'; },
      mSharedBig: function (app) { return '這部 486 MB 的影片先透過 Wi-Fi 從 Mac 下載，再交給' + sp(app) + '——是原始檔案，不是縮圖。'; },
      mNeedMac: '這部影片還在 Mac 上。回到 Wi-Fi 後馬上就能下載——也可以事先開啟「離線保留」。',
      downloaded: '已在 iPhone',
      video: function (n) { return { t: '暑假旅行 ' + n + '.mp4', s: '影片 · 4:12 · 486 MB' }; },
      copies: [
        ['text', '王偉 · 護照號碼', '•••• 7730 · 2031 年到期'],
        ['image', '小雨 · 健保卡.jpg', '圖片 · 0.6 MB'],
        ['link', '疫苗預約小程式', 'https://vaccine.example/book'],
        ['text', '住家地址', '港口路 88 號 12 室'],
        ['text', 'Lily · passport no.', '•••• 4821 · Aug 2030']
      ],
      notes: [
        ['image', '疫苗接種紀錄.jpg', '圖片 · 1.2 MB'],
        ['text', '小雨 · 過敏史', '無'],
        ['image', '行照.jpg', '圖片 · 0.5 MB']
      ]
    }
  }[L];
  var tint = { text: 'var(--sky)', link: 'var(--primary)', code: 'var(--mint)', image: 'var(--coral)', video: 'var(--grape)' };
  function item(a) { return { kind: a[0], c: tint[a[0]], t: a[1], s: a[2] }; }
  var copies = T.copies.map(item), notes = T.notes.map(item);
  var ci = 0, ni = 0;

  function say(msg) { if (log) log.textContent = msg; }
  function makeRow(it, status, extra, cls) {
    var el = document.createElement('div');
    el.className = 'row' + (cls ? ' ' + cls : '');
    el.innerHTML = '<div class="tile" style="--c:' + it.c + '">' + ic(it.kind) + '</div>' +
      '<div class="txt"><b></b><small></small></div><span class="st ' + (extra || '') + '">' + status + '</span>';
    el.querySelector('b').textContent = it.t;
    el.querySelector('small').textContent = it.s;
    return el;
  }
  function trim(list, max) { while (list.children.length > max) list.removeChild(list.lastElementChild); }
  function flash(el) { el.classList.add('fresh'); setTimeout(function () { el.classList.remove('fresh'); }, 2200); }
  function setStatus(row, html, extra) { var s = row.querySelector('.st'); s.className = 'st ' + (extra || ''); s.style.color = ''; s.innerHTML = html; }

  function fly(dir, done) {
    if (reduce) { setTimeout(done, 150); return; }
    wire.classList.remove('fly-r', 'fly-l'); void wire.offsetWidth;
    wire.classList.add(dir === 'r' ? 'fly-r' : 'fly-l');
    setTimeout(done, 900);
  }
  function deliver(item) {
    var to = item.to === 'phone' ? phList : macList;
    var status = item.big ? ic('download', 'sm') + item.big : ic('check', 'sm') + T.synced;
    var arrived = makeRow(item.it, status, item.big ? 'dl' : '');
    to.insertBefore(arrived, to.firstElementChild);
    trim(to, to === phList ? 5 : 6);
    flash(arrived);
    if (item.srcRow) setStatus(item.srcRow, ic('check', 'sm') + T.synced);
    say(item.msg);
  }
  function send(item) {
    if (!online) {
      queue.push(item);
      if (item.srcRow) setStatus(item.srcRow, T.waiting, 'wait');
      say(item.to === 'phone' ? T.mQueuedMac : T.mQueuedPhone);
      return;
    }
    if (item.srcRow) setStatus(item.srcRow, T.sending, 'wait');
    fly(item.to === 'phone' ? 'r' : 'l', function () { deliver(item); });
  }

  function toast(where, text) {
    var box = demo.querySelector(where), o = box.querySelector('.d-toast');
    if (o) o.remove();
    o = document.createElement('div'); o.className = 'd-toast'; o.innerHTML = ic('check', 'sm') + '<span></span>';
    o.querySelector('span').textContent = text;
    box.appendChild(o);
    setTimeout(function () { o.remove(); }, 3200);
  }
  var acts = {
    send: function () {
      if (!online) { say(T.mSendOff); return; }
      fly('l', function () {
        var r = makeRow({ kind: 'image', c: tint.image, t: T.photo[0], s: T.photo[1] }, ic('clock', 'sm') + T.history, '', 'history');
        r.querySelector('.st').style.color = 'var(--muted)';
        macList.insertBefore(r, macList.firstElementChild); trim(macList, 6); flash(r);
        lastClip = { row: r, it: { kind: 'image', c: tint.image, t: T.photo[0], s: T.photo[1] } };
        toast('.d-mac', T.tMac); say(T.mSend);
      });
    },
    copy: function (quiet) {
      var it = copies[ci++ % copies.length];
      var r = makeRow(it, ic('clock', 'sm') + T.history, '', 'history');
      r.querySelector('.st').style.color = 'var(--muted)';
      macList.insertBefore(r, macList.firstElementChild); trim(macList, 6); flash(r);
      lastClip = { row: r, it: it };
      if (!online) { say(T.mCopyOff); return; }
      if (quiet !== true) fly('r', function () { toast('.d-screen', T.tPhone); say(T.mCopy); });
    },
    star: function () {
      if (!lastClip || !lastClip.row.isConnected) acts.copy(true);
      var c = lastClip; lastClip = null;
      c.row.classList.remove('history');
      setStatus(c.row, ic('star', 'sm') + T.saved);
      flash(c.row);
      send({ to: 'phone', it: c.it, srcRow: c.row, msg: T.mStar });
    },
    note: function () {
      var it = notes[ni++ % notes.length];
      var r = makeRow(it, ic('check', 'sm') + T.saved);
      phList.insertBefore(r, phList.firstElementChild); trim(phList, 5); flash(r);
      send({ to: 'mac', it: it, srcRow: r, msg: T.mNote });
    },
    video: function () {
      var v = T.video(++seq);
      var it = { kind: 'video', c: tint.video, t: v.t, s: v.s };
      var r = makeRow(it, ic('star', 'sm') + T.saved);
      macList.insertBefore(r, macList.firstElementChild); trim(macList, 6); flash(r);
      send({ to: 'phone', it: it, srcRow: r, big: '486 MB', msg: T.mVideo });
    },
    share: function () {
      var top = phList.firstElementChild;
      if (!top) return;
      sheetTitle.textContent = top.querySelector('b').textContent;
      sheet.hidden = false;
      sheetRow = top;
      say(T.mPick);
      var first = sheet.querySelector('button'); if (first) first.focus({ preventScroll: true });
    },
    wifi: function () {
      online = !online;
      wire.classList.toggle('down', !online);
      wifiBtn.classList.toggle('on', !online);
      wifiBtn.setAttribute('aria-pressed', online ? 'false' : 'true');
      wifiBtn.querySelector('span').textContent = online ? T.leave : T.back;
      wifiBtn.querySelector('use').setAttribute('href', online ? '#i-wifioff' : '#i-wifi');
      wireChip.textContent = online ? T.same : T.away;
      wireNote.textContent = online ? T.noteOn : T.noteOff;
      phPill.textContent = online ? T.phOn : T.phOff;
      phPill.style.setProperty('--c', online ? 'var(--mint)' : 'var(--tang)');
      macPill.textContent = online ? T.macOn : T.macOff;
      macPill.style.setProperty('--c', online ? 'var(--mint)' : 'var(--muted)');
      if (online) {
        var q2 = queue.slice(); queue = [];
        if (!q2.length) say(T.mBack);
        q2.forEach(function (item, i) { setTimeout(function () { send(item); }, i * 450); });
      } else {
        say(T.mLeft);
      }
    }
  };
  var sheet = demo.querySelector('.d-sheet');
  var sheetTitle = demo.querySelector('.d-sheet-title');
  var sheetRow = null;
  function shareTo(app) {
    sheet.hidden = true;
    var row = sheetRow; sheetRow = null;
    if (!row) return;
    var st = row.querySelector('.st');
    var big = st && st.classList.contains('dl');
    if (big && !online) { say(T.mNeedMac); return; }
    if (big) setStatus(row, ic('check', 'sm') + T.downloaded);
    flash(row);
    say(big ? T.mSharedBig(app) : T.mShared(app, row.querySelector('b').textContent));
  }
  demo.addEventListener('click', function (e) {
    var to = e.target.closest('[data-to]');
    if (to) { shareTo(to.dataset.to); return; }
    if (!sheet.hidden && !e.target.closest('.d-sheet-card') && !e.target.closest('[data-act="share"]')) { sheet.hidden = true; sheetRow = null; }
    var b = e.target.closest('[data-act]');
    if (b && acts[b.dataset.act]) acts[b.dataset.act]();
  });
  demo.addEventListener('keydown', function (e) { if (e.key === 'Escape' && !sheet.hidden) { sheet.hidden = true; sheetRow = null; } });
})();
