// Ours, run in a world of its own at the end of the page: the page itself runs no script at all.
// G (which document), SIZE (text size in px) and SMOOTH are set in front of this.
const root = document.documentElement;
const post = o => webkit.messageHandlers.murmur.postMessage(JSON.stringify(Object.assign({g: G}, o)));
const groups = [];
for (const e of document.querySelectorAll('[data-s]')) {
  const n = +e.dataset.s;
  (groups[n] = groups[n] || []).push(e);
}
// A picture's caption is marked, not the whole figure with it.
for (let n = 0; n < groups.length; n++) {
  if (!groups[n]) continue;
  const spans = groups[n].filter(e => e.tagName === 'SPAN');
  if (spans.length) groups[n] = spans;
}
const order = Object.keys(groups).map(Number).sort((a, b) => a - b);
let marked = null, ours = 0, anchor = null, due = 0;

const box = n => {
  const all = groups[n];
  if (!all) return null;
  const first = all[0].getClientRects()[0] || all[0].getBoundingClientRect();
  return {top: first.top, bottom: first.bottom, left: first.left, width: first.width};
};
// The first sentence not wholly above the window: they are in document order, so halve.
const firstSeen = () => {
  let low = 0, high = order.length;
  while (low < high) {
    const mid = (low + high) >> 1, all = groups[order[mid]];
    if (all[all.length - 1].getBoundingClientRect().bottom > 8) high = mid; else low = mid + 1;
  }
  return order[Math.min(low, order.length - 1)] ?? 0;
};
const inView = () => {
  const b = marked === null ? null : box(marked);
  return !!b && b.bottom > 0 && b.top < innerHeight;
};
const note = () => {
  const n = firstSeen(), b = box(n);
  anchor = b && {n, top: b.top};
  return n;
};
const report = user => {
  const first = note();
  post({t: 'scroll', first, top: anchor ? Math.round(anchor.top) : 0, seen: inView(), user});
};
// Whether what is under the pointer can still be scrolled to the left or the right, so that two
// fingers there scroll it and do not go back.
let under = null, side = '';
const sideways = () => {
  let left = scrollX > 0, right = scrollX + root.clientWidth < root.scrollWidth - 1;
  for (let e = under; e && e !== document.body && e !== root; e = e.parentElement) {
    if (e.scrollWidth > e.clientWidth + 1 && /auto|scroll/.test(getComputedStyle(e).overflowX)) {
      left = left || e.scrollLeft > 0;
      right = right || e.scrollLeft + e.clientWidth < e.scrollWidth - 1;
    }
  }
  if (side !== left + ' ' + right) {
    side = left + ' ' + right;
    post({t: 'side', left, right});
  }
};
addEventListener('mouseover', e => { under = e.target.nodeType === 1 ? e.target : e.target.parentElement; sideways(); }, {passive: true});
addEventListener('scroll', sideways, {passive: true, capture: true});
// The contents beside the card only where both fit without squeezing it: the card is 43.6em, the
// list 300px, and a margin each side.
const toc = document.querySelector('.toc');
const fit = () => root.classList.toggle('contents', !!toc && innerWidth >= 43.6 * parseFloat(getComputedStyle(document.body).fontSize) + 344);
const move = (by, smooth) => {
  ours = performance.now() + (smooth ? 900 : 150);
  window.scrollBy({top: by, behavior: smooth ? 'smooth' : 'instant'});
};
// Text reflowed: what was at the top stays there.
const hold = () => {
  const b = anchor && box(anchor.n);
  if (b && window.scrollY > 0) move(b.top - anchor.top, false);
};

// A picture whose file has gone is said in words, not left as an empty box its size.
for (const img of document.images) {
  const gone = () => {
    const p = document.createElement('p');
    p.className = 'missing';
    p.textContent = img.alt || 'Picture missing';
    img.replaceWith(p);
  };
  if (img.complete && !img.naturalWidth) gone(); else img.addEventListener('error', gone);
}

window.murmur = {
  mark(n) {
    if (marked !== null) for (const e of groups[marked] || []) e.classList.remove('mark');
    marked = n;
    if (n !== null) for (const e of groups[n] || []) e.classList.add('mark');
  },
  // As reader::scroll: left alone while comfortably in view, else brought a quarter of the way
  // down. A heading gone to is put near the top wherever it was, and at once.
  reveal(n, heading, covered) {
    const b = box(n);
    if (!b) return;
    const height = innerHeight - covered;
    let by = null;
    if (heading) by = b.top - Math.max(height * 0.06, 24);
    else if (b.top < height * 0.04 || b.bottom > height * 0.85) by = b.top - height * 0.25;
    if (by !== null) move(by, SMOOTH && !heading);
  },
  // Back to where the reading had been scrolled to: that sentence first in view, unmarked.
  go(n) {
    const b = box(n);
    if (b && n !== order[0]) move(b.top - 16, false);
  },
  // Back to a spot noted before a jump.
  back(n, top) {
    const b = box(n);
    // Nothing noted yet means the page had not been scrolled.
    if (n === order[0] && top <= 0) window.scrollTo(0, 0);
    else if (b) move(b.top - top, false);
  },
  size(px) {
    note();
    root.style.setProperty('--size', px + 'px');
    fit();
    hold();
  },
  // Which section is being read: the last listed one at or before it.
  here(i) {
    if (!toc) return;
    let on = null;
    for (const a of toc.querySelectorAll('a')) {
      a.removeAttribute('aria-current');
      if (+a.dataset.c <= i) on = a;
    }
    if (on) {
      on.setAttribute('aria-current', 'true');
      const r = on.getBoundingClientRect();
      if (r.top < 60 || r.bottom > innerHeight - 100) toc.scrollTop += r.top - innerHeight / 3;
    }
  },
  // For test runs.
  point(n) {
    const b = box(n);
    return b && [b.left + Math.min(b.width / 2, 40), (b.top + b.bottom) / 2];
  },
  state() {
    return [scrollY, firstSeen(), marked, inView(), getSelection().toString().length, document.querySelectorAll('.mark').length, root.scrollHeight, getComputedStyle(document.body).fontSize].join(' ');
  },
};

addEventListener('scroll', () => {
  const user = performance.now() > ours;
  if (performance.now() - due > 100) {
    due = performance.now();
    report(user);
  }
  clearTimeout(window.later);
  window.later = setTimeout(() => report(user), 120);
}, {passive: true});
// A hand on the wheel or keys takes over from a scroll of ours.
for (const kind of ['wheel', 'keydown']) addEventListener(kind, () => { ours = 0; }, {passive: true});
addEventListener('resize', () => { fit(); hold(); });
// A press in the list, or Return on it, is a press on the glider's row.
if (toc) toc.addEventListener('click', e => {
  const a = e.target.closest('a[data-c]');
  e.preventDefault();
  e.stopPropagation();
  if (a) post({t: 'contents', n: +a.dataset.c});
});

let from = null, before = '';
addEventListener('mousedown', e => {
  if (e.target.closest && e.target.closest('.toc')) return;
  from = [e.clientX, e.clientY];
  before = getSelection().toString();
  ours = 0;
});
addEventListener('click', e => {
  const at = e.target.closest ? e.target : e.target.parentElement;
  if (at.closest('.toc')) return;
  if (e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey || at.closest('a')) return;
  if (from && Math.hypot(e.clientX - from[0], e.clientY - from[1]) > 4) return;
  const selected = getSelection().toString();
  if (e.detail === 1 && selected) {
    if (selected !== before) return;
    getSelection().removeAllRanges();
  }
  const s = at.closest('[data-s]');
  post({t: 'click', n: s ? +s.dataset.s : null, count: e.detail});
});

window.murmur.size(SIZE);
post({t: 'ready'});
