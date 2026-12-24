// The page of chappe-bus. The service sends an event for every change:
//   msg:<project>/<topic>  a message was stored
//   board                  the registry changed (who is working)
//   nav                    a project or topic appeared
//   (empty)                events were lost, fetch everything again.
// The page fetches the part it shows again. Without JavaScript every form still
// works as a plain form: reload the page to see news.
(() => {
  const main = document.querySelector('.main');
  if (!main) return;
  const project = main.dataset.project;
  const topic = main.dataset.topic;
  const feed = document.getElementById('messages');
  const people = document.getElementById('people');
  const board = document.getElementById('board');
  const navBox = document.getElementById('nav');
  const composer = document.querySelector('.composer');
  const box = composer && composer.querySelector('textarea');

  const localise = (root) => {
    root.querySelectorAll('time[datetime]').forEach((t) => {
      const d = new Date(t.getAttribute('datetime'));
      if (!isNaN(d)) t.textContent = d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', hour12: false });
    });
  };
  // The headers of a table name its cells where a narrow screen stacks them.
  const labelCells = (root) => {
    root.querySelectorAll('table').forEach((t) => {
      const heads = [...t.querySelectorAll('thead th')].map((th) => th.textContent);
      t.querySelectorAll('tbody tr').forEach((tr) => {
        [...tr.cells].forEach((td, i) => { if (heads[i]) td.dataset.label = heads[i]; });
      });
    });
  };
  const nearBottom = () => feed && feed.scrollHeight - feed.scrollTop - feed.clientHeight < 80;
  const toBottom = () => { if (feed) feed.scrollTop = feed.scrollHeight; };
  const get = async (url) => {
    try {
      const r = await fetch(url);
      return r.ok ? await r.text() : null;
    } catch (_) { return null; /* the next event or reconnect retries */ }
  };

  // ---- folded groups and the sidebar filter ----
  // A <details data-fold="key"> keeps the state the viewer chose, in localStorage when the
  // browser allows it. The filter narrows projects and topics by name and opens what matches.
  const filter = document.getElementById('nav-filter');
  const saved = {
    get: (k) => { try { return window.localStorage.getItem('fold:' + k); } catch (_) { return null; } },
    set: (k, v) => { try { window.localStorage.setItem('fold:' + k, v); } catch (_) { /* storage off or full */ } },
  };
  // Opening or closing from the script is not the viewer's choice: mark it so it is not saved.
  // The flag holds the state the script set; a toggle that arrives in that state is the script's.
  const setOpen = (d, open) => {
    if (d.open !== open) { d.dataset.auto = open ? '1' : '0'; d.open = open; }
  };
  const restoreFolds = (root) => {
    if (!root) return;
    root.querySelectorAll('details[data-fold]').forEach((d) => {
      if (!d.dataset.dflt) d.dataset.dflt = d.open ? '1' : '0';
      const want = saved.get(d.dataset.fold);
      setOpen(d, (want === null ? d.dataset.dflt : want) === '1');
    });
  };
  document.addEventListener('toggle', (e) => {
    const d = e.target;
    if (!d.dataset || !d.dataset.fold) return;
    if (d.dataset.auto !== undefined) {
      const mine = d.dataset.auto === (d.open ? '1' : '0');
      delete d.dataset.auto;
      if (mine) return;
    }
    saved.set(d.dataset.fold, d.open ? '1' : '0');
  }, true);
  const applyFilter = () => {
    if (!navBox) return;
    const q = filter ? filter.value.trim().toLowerCase() : '';
    if (!q) {
      navBox.querySelectorAll('[hidden]').forEach((el) => { el.hidden = false; });
      restoreFolds(navBox);
      return;
    }
    navBox.querySelectorAll('details.proj').forEach((p) => {
      if (!p.dataset.dflt) p.dataset.dflt = p.open ? '1' : '0';
      const byName = (p.dataset.name || '').toLowerCase().includes(q);
      let any = false;
      p.querySelectorAll('li[data-name]').forEach((li) => {
        const match = byName || li.dataset.name.toLowerCase().includes(q);
        li.hidden = !match;
        any = any || match;
      });
      p.hidden = !byName && !any;
      if (!p.hidden) setOpen(p, true);
    });
    const group = navBox.querySelector('details.quiet-group');
    if (group) {
      if (!group.dataset.dflt) group.dataset.dflt = group.open ? '1' : '0';
      group.hidden = !group.querySelector('details.proj:not([hidden])');
      setOpen(group, true);
    }
  };
  if (filter) {
    filter.hidden = false;
    filter.addEventListener('input', applyFilter);
  }

  // A topic has a fragment of its own; the page of a session or of a thread has none, so
  // its feed is taken from the page fetched again.
  const feedHtml = async () => {
    if (project) return get('/p/' + encodeURIComponent(project) + '/' + encodeURIComponent(topic) + '/messages');
    const page = await get(location.pathname);
    if (page === null) return null;
    const fresh = new DOMParser().parseFromString(page, 'text/html').getElementById('messages');
    return fresh && fresh.innerHTML;
  };
  const refreshFeed = async () => {
    if (!feed) return;
    const html = await feedHtml();
    if (html === null) return;
    const stick = nearBottom();
    feed.innerHTML = html;
    localise(feed);
    if (stick) toBottom();
  };
  const refreshPeople = async () => {
    if (!people || !project) return;
    const html = await get('/p/' + encodeURIComponent(project) + '/people');
    if (html !== null) { people.innerHTML = html; restoreFolds(people); }
  };
  const refreshBoard = async () => {
    if (!board) return;
    const html = await get('/board');
    if (html !== null) { board.innerHTML = html; labelCells(board); }
  };
  const refreshNav = async () => {
    if (!navBox) return;
    const q = project ? '?project=' + encodeURIComponent(project) + '&topic=' + encodeURIComponent(topic) : '';
    const html = await get('/nav' + q);
    if (html !== null) { navBox.innerHTML = html; applyFilter(); }
  };
  const refreshAll = () => { refreshFeed(); refreshPeople(); refreshBoard(); refreshNav(); };

  if (window.EventSource) {
    const events = new EventSource('/events');
    events.onmessage = (e) => {
      const data = e.data;
      if (data === '') refreshAll();
      else if (data === 'board') { refreshBoard(); refreshPeople(); }
      else if (data === 'nav') refreshNav();
      else if (data.startsWith('msg:')) {
        // Without a project the page does not say which messages are its own.
        if (!project || data === 'msg:' + project + '/' + topic) refreshFeed();
        refreshNav(); // the counters of the topics
      }
    };
    // Also covers what happened while the connection was down.
    events.onopen = refreshAll;
  }
  // A session turns idle without any event, so the panels age by the clock.
  // The state of an ask (waiting, out of time) changes the same way.
  setInterval(() => { refreshBoard(); refreshPeople(); refreshFeed(); }, 60000);

  // ---- the composer: Enter sends, Shift+Enter makes a new line ----
  if (composer && box) {
    const grow = () => { box.style.height = 'auto'; box.style.height = Math.min(box.scrollHeight, 160) + 'px'; };
    box.addEventListener('input', grow);
    box.addEventListener('keydown', (e) => {
      if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) {
        e.preventDefault();
        if (box.value.trim()) composer.requestSubmit();
      }
    });
    composer.addEventListener('submit', async (e) => {
      if (!window.fetch) return;
      e.preventDefault();
      const button = composer.querySelector('button');
      button.disabled = true;
      try {
        const r = await fetch(composer.action, {
          method: 'POST',
          headers: { 'Content-Type': 'application/x-www-form-urlencoded' },
          body: new URLSearchParams(new FormData(composer)),
        });
        if (r.ok) {
          box.value = '';
          grow();
          await refreshFeed();
          toBottom();
        } else {
          composer.submit(); // let the server explain on its own page
        }
      } catch (_) {
        composer.submit();
      } finally {
        button.disabled = false;
      }
    });
  }

  // ---- narrow screens ----
  const close = () => document.body.classList.remove('nav-open', 'people-open');
  const toggle = (cls) => () => {
    const open = document.body.classList.contains(cls);
    close();
    if (!open) document.body.classList.add(cls);
  };
  const menu = document.getElementById('menu');
  const toggler = document.getElementById('people-toggle');
  const scrim = document.getElementById('scrim');
  if (menu) menu.addEventListener('click', toggle('nav-open'));
  if (toggler) toggler.addEventListener('click', toggle('people-open'));
  if (scrim) scrim.addEventListener('click', close);
  document.addEventListener('keydown', (e) => { if (e.key === 'Escape') close(); });

  // A page is read when the viewer touches it, not when something (a check) merely loads it.
  const readUrl = project
    ? '/p/' + encodeURIComponent(project) + '/' + encodeURIComponent(topic) + '/read'
    : (location.pathname === '/notifications' ? '/notifications/read' : null);
  if (readUrl && window.fetch) {
    const mark = () => {
      events.forEach((name) => document.removeEventListener(name, mark));
      fetch(readUrl, { method: 'POST' }).catch(() => {});
    };
    const events = ['pointerdown', 'keydown', 'wheel', 'touchstart'];
    const arm = () => events.forEach((name) => document.addEventListener(name, mark, { once: true, passive: true }));
    arm();
    // New messages can be read again.
    window.addEventListener('focus', arm);
  }

  localise(document);
  labelCells(document);
  applyFilter();
  restoreFolds(people);
  // A link to a message opens the topic at that message; otherwise the feed starts at its end.
  const target = /^#m\d+$/.test(location.hash) && document.getElementById(location.hash.slice(1));
  if (target) target.scrollIntoView({ block: 'center' });
  else toBottom();
})();
