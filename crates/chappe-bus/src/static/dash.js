// The new pages refresh in place: the service sends an event for every change, and a timer
// (the server says how often) covers what changes by the clock. Rows slide to their new place,
// and the lists stand still while the pointer or the keyboard is on them.
(() => {
  const view = document.getElementById('view');
  if (!view || !window.fetch) return;
  const seconds = Number(document.body.dataset.refresh) || 0;
  const calm = window.matchMedia('(prefers-reduced-motion: reduce)');
  let held = false;
  let busy = false;
  let again = false;

  // Table cells get the name of their column, for the narrow layout.
  const label = (root) => {
    root.querySelectorAll('table.cards').forEach((t) => {
      const heads = [...t.querySelectorAll('thead th')].map((th) => th.textContent);
      t.querySelectorAll('tbody tr').forEach((tr) => {
        [...tr.cells].forEach((td, i) => { if (heads[i]) td.dataset.label = heads[i]; });
      });
    });
  };

  const places = () => new Map([...view.querySelectorAll('[data-flip] > [id]')]
    .map((el) => [el.id, el.getBoundingClientRect().top]));

  const apply = (fresh) => {
    const was = places();
    const open = new Set([...view.querySelectorAll('details[open]')].map((d) => d.id).filter(Boolean));
    const known = new Map([...view.querySelectorAll('[data-flip] > [id]')].map((el) => [el.id, el.textContent]));
    view.replaceChildren(...fresh.childNodes);
    label(view);
    view.querySelectorAll('details').forEach((d) => { if (open.has(d.id)) d.open = true; });
    if (calm.matches || !known.size) return;
    view.querySelectorAll('[data-flip] > [id]').forEach((el) => {
      const before = was.get(el.id);
      const moved = before === undefined ? -46 : before - el.getBoundingClientRect().top;
      if (known.get(el.id) === undefined) el.classList.add('hit');
      if (moved && el.animate) {
        el.animate([{ transform: 'translateY(' + moved + 'px)', opacity: before === undefined ? 0 : 1 }, { transform: 'none', opacity: 1 }],
          { duration: 520, easing: 'cubic-bezier(.2,.7,.2,1)' });
      }
    });
  };

  const refresh = async () => {
    if (held || document.hidden) return;
    if (busy) { again = true; return; }
    busy = true;
    try {
      const r = await fetch(location.pathname + location.search);
      if (r.ok) {
        const page = new DOMParser().parseFromString(await r.text(), 'text/html');
        const fresh = page.getElementById('view');
        if (fresh && !held) apply(fresh);
      }
    } catch (_) { /* the next event or tick retries */ }
    busy = false;
    if (again) { again = false; refresh(); }
  };

  const onList = (el) => el && el.closest && el.closest('.list, .held, table');
  view.addEventListener('pointerover', (e) => { if (e.pointerType === 'mouse') held = !!onList(e.target); });
  view.addEventListener('pointerleave', () => { held = false; });
  view.addEventListener('focusin', (e) => { held = !!(onList(e.target) && e.target.matches(':focus-visible')); });
  view.addEventListener('focusout', () => { held = false; });

  if (window.EventSource) {
    const events = new EventSource('/events');
    events.onmessage = refresh;
  }
  if (seconds > 0) setInterval(refresh, seconds * 1000);
  label(view);
})();
