// Run in the fetched page, in our own world, once its article has been found: which figures are
// drawn rather than written, and where each one is so that it can be photographed. ARG is set in
// front of this: -1 to choose them, else the number of the one to bring into view and measure.
const all = (root, sel) => Array.from(Element.prototype.querySelectorAll.call(root, sel));
const body = Object.getOwnPropertyDescriptor(Document.prototype, 'body').get.call(document);
const root = Object.getOwnPropertyDescriptor(Document.prototype, 'documentElement').get.call(document);
const rect = e => Element.prototype.getBoundingClientRect.call(e);
// Kept for screen readers only, or not shown at all.
const unseen = e => {
  const s = getComputedStyle(e);
  if (s.display === 'none') return true;
  if (s.position !== 'absolute' && s.position !== 'fixed') return false;
  const r = rect(e);
  return r.width <= 2 || r.height <= 2 || /rect\(0|inset\(50%|inset\(100%/.test(s.clip + s.clipPath);
};
const shown = (e, top) => { for (; e && e !== top; e = e.parentElement) if (unseen(e)) return false; return true; };
const big = (e, w, h) => { const r = rect(e); return r.width >= w && r.height >= h; };
const squash = e => e.textContent.replace(/\s+/g, ' ').trim();
// Writing with few spaces in it (Chinese, Japanese, Thai), which cannot be counted by words.
const unspaced = t => /[\u3002\uff01\uff1f]["\u201d\u300d\u300f\uff09)]?$/.test(t) || (t.length >= 20 && (t.match(/ /g) || []).length * 10 < t.length && (t.match(/[^\x00-\u024f\u2000-\u206f]/g) || []).length * 2 > t.length);
// How many characters of it are in sentences.
const sentences = f => all(f, '*').filter(e => !e.children.length && !e.closest('figcaption, style, script') && shown(e, f)).map(squash)
  .filter(t => (t.length >= 60 || /[.!?]["\u201d]?$/.test(t)) && t.split(' ').length >= 6 || unspaced(t)).reduce((n, t) => n + t.length, 0);
const texts = (f) => {
  const found = [];
  const walker = Document.prototype.createTreeWalker.call(document, f, NodeFilter.SHOW_TEXT);
  for (let n = walker.nextNode(); n; n = walker.nextNode()) {
    const t = n.data.replace(/\s+/g, ' ').trim();
    const p = n.parentElement;
    if (t && !p.closest('figcaption, style, script') && shown(p, f)) found.push(t.length);
  }
  return found;
};

// A table stays a table, and prose, quotes and code stay words.
const drawn = f => {
  if (!big(f, 120, 60)) return false;
  if (all(f, 'table').some(t => shown(t, f.parentElement))) return false;
  if (f.querySelector('pre, blockquote, video, iframe')) return false;
  const drawing = all(f, 'svg, canvas').some(e => !e.closest('figcaption') && big(e, 120, 80) && shown(e, f));
  if (!drawing && all(f, 'img').some(e => big(e, 150, 100))) return false;
  const lengths = texts(f);
  const total = lengths.reduce((a, b) => a + b, 0);
  const prose = lengths.filter(n => n >= 90).reduce((a, b) => a + b, 0);
  // Lists and paragraphs of real length are words, however they are laid out; a legend is not.
  if (all(f, 'li').filter(e => shown(e, f) && squash(e).length >= 40).length >= 3 || (!drawing && all(f, 'p').filter(e => shown(e, f) && squash(e).length >= 60).length >= 2)) return false;
  if (drawing) return !(total > 600 && prose * 2 > total);
  if (sentences(f) * 2 >= total) return false;
  return lengths.length >= 8 && prose * 2 < total && all(f, '*').some(e => /flex|grid/.test(getComputedStyle(e).display));
};

if (ARG < 0) {
  // The page may carry marks named like ours, which would have the wrong thing photographed.
  for (const e of document.querySelectorAll('[data-mm-fig], [data-mm-alt], [data-mm-was], [data-mm-off]')) for (const a of ['data-mm-fig', 'data-mm-alt', 'data-mm-was', 'data-mm-off']) e.removeAttribute(a);
  let found = [];
  for (const f of all(body, 'figure').filter(f => !f.parentElement.closest('figure'))) {
    const tables = all(f, 'table').filter(t => shown(t, f.parentElement));
    if (!tables.length) { found.push(f); continue; }
    // The table stays a table; a drawing that shares its figure is still photographed.
    const parts = all(f, 'div, svg, canvas').filter(e => !e.closest('figcaption, table') && !tables.some(t => e.contains(t)) && shown(e, f) && drawn(e));
    found.push(...parts.filter(e => !parts.some(o => o !== e && o.contains(e))));
  }
  const main = body.querySelector('article, main, [role=main]') || body;
  // Not what is above the first paragraph: that is the page's own dressing.
  const first = main.querySelector('p');
  found = found.concat(all(main, 'svg, canvas').filter(e => first && first.compareDocumentPosition(e) & Node.DOCUMENT_POSITION_FOLLOWING && !e.parentElement.closest('figure, svg, a, button, nav, header, footer, aside') && big(e, 240, 140)));
  let k = 0, tallest = 0;
  for (const f of found) {
    if (k >= 40) break;
    if (!(f.closest('figure') ? drawn(f) : shown(f, body))) continue;
    f.setAttribute('data-mm-fig', k++);
    tallest = Math.max(tallest, rect(f).height);
  }
  return JSON.stringify({count: k, tallest});
}

const f = body.querySelector(`[data-mm-fig="${ARG}"]`);
if (!f) return '';
if (!root.querySelector('style[data-mm-still]')) {
  const still = Document.prototype.createElement.call(document, 'style');
  still.setAttribute('data-mm-still', '');
  still.textContent = '*,*::before,*::after{animation-duration:1ms!important;animation-delay:0s!important;transition-duration:0s!important;transition-delay:0s!important;scroll-behavior:auto!important}';
  root.appendChild(still);
}
f.scrollIntoView({block: 'start'});
window.scrollBy(0, -24);
// Some are drawn only once they come into view.
await new Promise(r => setTimeout(r, 450));
// Bars, banners and popovers that stay put would lie over it.
for (const e of all(body, '*')) {
  const p = getComputedStyle(e).position;
  if ((p === 'fixed' || p === 'sticky') && !f.contains(e) && !e.contains(f)) {
    if (!e.hasAttribute('data-mm-was')) e.setAttribute('data-mm-was', e.style.visibility);
    e.style.setProperty('visibility', 'hidden', 'important');
  }
}
// What of it cannot be seen as it is photographed (another tab's panel) is not read after it.
for (const e of all(f, '*')) {
  const s = getComputedStyle(e);
  if (unseen(e) || s.visibility === 'hidden' || s.opacity === '0') e.setAttribute('data-mm-off', ''); else e.removeAttribute('data-mm-off');
}
// What of it actually paints, the caption aside.
let left = Infinity, top = Infinity, right = -Infinity, bottom = -Infinity;
const take = r => {
  if (r.width < 1 || r.height < 1) return;
  left = Math.min(left, r.left); top = Math.min(top, r.top); right = Math.max(right, r.right); bottom = Math.max(bottom, r.bottom);
};
const look = e => {
  if (e.localName === 'figcaption' || unseen(e)) return;
  const s = getComputedStyle(e);
  if (s.visibility !== 'hidden') {
    const paints = /^(svg|img|canvas)$/.test(e.localName) || Array.from(e.childNodes).some(n => n.nodeType === 3 && n.data.trim()) ||
      (s.backgroundColor !== 'rgba(0, 0, 0, 0)' && e !== f) || s.backgroundImage !== 'none' || parseFloat(s.borderTopWidth) > 0 || parseFloat(s.borderLeftWidth) > 0;
    if (paints) take(rect(e));
  }
  if (e.localName !== 'svg') Array.from(e.children).forEach(look);
};
look(f);
left = Math.max(0, left - 10); top = Math.max(0, top - 10);
right = Math.min(innerWidth, right + 10); bottom = Math.min(innerHeight, bottom + 10);
if (!(right - left >= 80 && bottom - top >= 40)) return '';
const named = f.getAttribute('aria-label') || f.getAttribute('title') || (f.querySelector('svg[aria-label], [role=img][aria-label]') || f).getAttribute('aria-label') || '';
f.setAttribute('data-mm-alt', named);
return JSON.stringify({x: left, y: top, w: right - left, h: bottom - top});
