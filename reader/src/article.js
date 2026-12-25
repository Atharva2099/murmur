// Run in a world of our own, after Readability.js: the page's own script cannot reach anything
// here. It works on a copy of the document and gives back plain data as JSON. No HTML leaves it.
const MATH_TAGS = new Set(['math','mrow','mi','mn','mo','mtext','mspace','ms','msup','msub','msubsup','mfrac','msqrt','mroot','mover','munder','munderover','mtable','mtr','mtd']);
// The page can hide the document's own properties behind elements named like them, so each is
// asked of the prototype that defines it.
const own = k => {
  for (let p = Document.prototype; p; p = Object.getPrototypeOf(p)) {
    const d = Object.getOwnPropertyDescriptor(p, k);
    if (d) return d.get ? d.get.call(document) : d.value.bind(document);
  }
};
const live = {};
for (const k of ['documentElement', 'body', 'readyState', 'baseURI', 'title', 'cloneNode', 'querySelector', 'querySelectorAll']) live[k] = own(k);
if (!live.documentElement || !live.body) return JSON.stringify({ready: live.readyState, chars: 0});
// What the page's own styles say, which a copy does not have: what stands on a line of its own,
// and what is not shown or is there for screen readers only.
// First, what was hidden to photograph a figure is shown again, or it would be taken for hidden.
for (const e of Element.prototype.querySelectorAll.call(live.body, '[data-mm-was]')) { e.style.visibility = e.getAttribute('data-mm-was'); e.removeAttribute('data-mm-was'); }
const flat = s => (s || '').replace(/\s+/g, ' ').trim().toLowerCase();
const onScreen = flat(live.body.innerText);
for (const e of Array.from(Element.prototype.querySelectorAll.call(live.body, '*')).slice(0, 30000)) {
  e.removeAttribute('data-mm-keep');
  // A paragraph the page wrote as one, not one Readability makes of a box: what it sets on lines
  // of their own (fractions and the like) stays in it.
  if (e.localName === 'p') e.setAttribute('data-mm-p', '');
  if (e.closest('math, mjx-container, mjx-assistive-mml, .katex, svg, noscript, script, style, picture') || e.querySelector('math, script[type^="math/"]')) continue;
  const s = getComputedStyle(e);
  if (e.localName === 'br' || e.localName === 'source') continue;
  if (e.matches('td, th')) {
    const to = /right|end$/.test(s.textAlign) ? 'r' : /center/.test(s.textAlign) && (e.localName === 'td' || e.colSpan > 1) ? 'c' : '';
    if (to) e.setAttribute('data-mm-al', to); else e.removeAttribute('data-mm-al');
  }
  // What is folded away (read more, a second tab) is still the article: only a control's label,
  // or a copy of what is on screen, is not.
  let hidden = false;
  if (s.display === 'none' && !e.matches('img, figure')) {
    const t = flat(e.textContent);
    const words = e.matches('p, li, pre') || !!e.querySelector('p, li, pre');
    // A note or tooltip tucked into a sentence would be read in the middle of it.
    // Unless it is the rest of the paragraph, behind a "read more".
    const p = e.parentElement.closest('p');
    // A footnote at the end of a paragraph is not that: it has a marker, a note's name or sources.
    const marker = e.previousElementSibling;
    let rest = !!p && t.length >= 60 && !(marker && marker.matches('sup, label, input')) && !/note|tooltip|popover|popup/i.test((e.getAttribute('class') || '') + ' ' + (e.getAttribute('role') || '')) && !e.querySelector('a');
    for (let n = e; rest && n !== p; n = n.parentElement) for (let s = n.nextSibling; s; s = s.nextSibling) if (s.textContent.trim() && !(s.nodeType === 1 && s.matches('a, button'))) rest = false;
    hidden = !t || (!words && (t.length < 40 && !/[.!?]$/.test(t) || !!p && !rest)) || onScreen.includes(t);
    if (!hidden && words && !e.closest('nav, dialog, menu, [aria-modal], [role=dialog]')) e.setAttribute('data-mm-keep', '');
  }
  if (!hidden && s.position === 'absolute') {
    const r = e.getBoundingClientRect();
    hidden = (r.width <= 1 && r.height <= 1) || /rect\(0|inset\(50%|inset\(100%/.test(s.clip + s.clipPath) || r.right < -500 || r.left < -2000;
  }
  if (hidden) e.setAttribute('data-mm-gone', '');
  else e.removeAttribute('data-mm-gone');
  if (s.cssFloat === 'none' && /^(block|flex|grid|list-item|table|table-cell|flow-root)$/.test(s.display)) e.setAttribute('data-mm-b', '');
}
const doc = live.cloneNode(true);
// Nor in the copy, which Readability walks.
Element.prototype.querySelectorAll.call(Document.prototype.querySelector.call(doc, ':root'), 'img,form,iframe,embed,object,input,select,textarea,button,output,fieldset').forEach(e => {
  e.removeAttribute('name');
  if (e.localName !== 'img' && e.localName !== 'iframe') e.removeAttribute('id');
  e.removeAttribute('form');
});
const abs = u => { if (!u || !u.trim()) return ''; try { const a = new URL(u, live.baseURI); return /^https?:$/.test(a.protocol) ? a.href : ''; } catch (e) { return ''; } };
const all = (root, sel) => Array.from(root.querySelectorAll(sel));
const squash = s => (s || '').replace(/\s+/g, ' ').trim();

// The attribute also hides messages of forms and popups: only tabs and code are brought out by it.
all(doc, '[data-mm-keep]').forEach(e => { if (!e.closest('form') && (e.matches('[role=tabpanel], pre') || e.querySelector('pre'))) e.removeAttribute('hidden'); e.removeAttribute('aria-hidden'); e.style.display = ''; });
// Whole sentences of some length, not the labels and values of a chart nor a piece of one.
// Writing with few spaces in it (Chinese, Japanese, Thai) is shorter for what it says.
const sentence = t => /[.!?\u2026\u3002\uff01\uff1f]["'\u201d\u2019\u300d\u300f\uff09)\]]*$/.test(t) && !/^\p{Ll}/u.test(t) &&
  t.length >= ((t.match(/ /g) || []).length * 10 < t.length && (t.match(/[^\x00-\u024f\u2000-\u206f]/g) || []).length * 2 > t.length ? 20 : 60);
const FORMULA = 'math, .katex, mjx-container, mjx-assistive-mml, .MathJax, .MathJax_Preview, script[type^="math/"]';

// Each photographed figure becomes a picture with the figure's own caption.
if (typeof SHOTS !== 'undefined') for (const [k, w, h] of SHOTS) {
  const f = Element.prototype.querySelector.call(Document.prototype.querySelector.call(doc, ':root'), `[data-mm-fig="${k}"]`);
  if (!f) continue;
  const figure = Document.prototype.createElement.call(doc, 'figure'), img = Document.prototype.createElement.call(doc, 'img');
  img.setAttribute('src', 'https://murmur-shot.invalid/' + k);
  img.setAttribute('data-mm-w', w);
  img.setAttribute('data-mm-h', h);
  img.setAttribute('alt', f.getAttribute('data-mm-alt') || '');
  figure.appendChild(img);
  // What it says in sentences is still read, after it.
  const said = new Map();
  const walker = Document.prototype.createTreeWalker.call(doc, f, NodeFilter.SHOW_TEXT | NodeFilter.SHOW_ELEMENT);
  let broken = false, last = null;
  for (let n = walker.nextNode(); n; n = walker.nextNode()) {
    if (n.nodeType === 1) { broken = broken || n.localName === 'br'; continue; }
    const p = n.parentElement;
    if (p.closest(FORMULA + ', figcaption, style, script, annotation, desc, title, button, [role=tab], [role=tablist], [data-mm-gone], [data-mm-off], table')) continue;
    const box = p.closest('[data-mm-b], p, li, div, text, figure') || f;
    // Pieces set apart on the page are apart here.
    if (last && last !== p && (broken || [p, last].some(e => e.matches('text, tspan, [data-mm-b]')))) broken = true;
    said.set(box, (said.get(box) || '') + (broken ? ' ' : '') + n.data);
    broken = false; last = p;
  }
  // A sentence set over several lines of drawn text is put together; where that is in doubt
  // (the line before reads as unfinished prose) neither is read.
  const lines = [];
  let before = null;
  for (const [box, raw] of said) {
    const t = squash(raw), drawn = box.localName === 'text';
    const open = drawn && before && before.parent === box.parentElement && !/[.!?\u2026\u3002\uff01\uff1f:]["\u201d)]*$/.test(before.t);
    if (open && /^\p{Ll}/u.test(t)) before.t += ' ' + t;
    else {
      const line = {t, parent: box.parentElement, lost: !!(open && before.t.length >= 20), formula: !!box.querySelector(FORMULA)};
      lines.push(line);
      before = drawn ? line : null;
    }
  }
  for (const t of new Set(lines.filter(l => !l.lost && !l.formula).map(l => l.t))) {
    if (!sentence(t)) continue;
    const note = Document.prototype.createElement.call(doc, 'p');
    note.setAttribute('data-mm-note', '');
    note.textContent = t;
    figure.appendChild(note);
  }
  Element.prototype.querySelectorAll.call(f, 'figcaption').forEach(c => figure.appendChild(c));
  f.replaceWith(figure);
}

// The sizes the pictures loaded at, which a copy does not have.
{
  const a = all(live, 'img'), b = all(doc, 'img');
  if (a.length === b.length) a.forEach((img, i) => {
    if (img.complete && img.naturalWidth) { b[i].setAttribute('data-mm-w', img.naturalWidth); b[i].setAttribute('data-mm-h', img.naturalHeight); }
  });
}

// Maths is taken out first, as Readability would break it, and a marker left in its place.
const maths = [];
// No deeper than is read back, and `budget.cut` says when something was left out.
const tree = (el, budget, depth = 0) => {
  if (depth > 30) { budget.cut = true; return null; }
  const tag = el.localName;
  if (tag === 'semantics' || tag === 'mstyle' || tag === 'mpadded' || tag === 'merror' || tag === 'menclose') {
    const kids = Array.from(el.children).filter(c => !/^annotation/.test(c.localName));
    if (kids.length === 1) return tree(kids[0], budget, depth + 1);
    return {g: 'mrow', k: kids.map(c => tree(c, budget, depth + 1)).filter(Boolean)};
  }
  if (!MATH_TAGS.has(tag) || --budget.n < 0) return null;
  const kids = Array.from(el.children).map(c => tree(c, budget, depth + 1)).filter(Boolean);
  return {g: tag, x: el.children.length ? '' : squash(el.textContent), k: kids};
};
const lift = (node, math, tex, display) => {
  let m = null;
  if (math) {
    const note = math.querySelector('annotation[encoding="application/x-tex"]');
    tex = tex || (note && note.textContent) || math.getAttribute('alttext') || '';
    const limit = {n: 1500};
    let t = null;
    try { t = tree(math, limit); } catch (e) {}
    if (!limit.cut && t && t.g === 'math' && t.k.length) {
      const c = math.cloneNode(true);
      all(c, 'annotation, annotation-xml').forEach(a => a.remove());
      // Each name, number and sign apart, so that it is not read as one word.
      const words = all(c, '*').filter(e => !e.children.length).map(e => squash(e.textContent)).filter(Boolean).join(' ');
      m = {ml: t, x: words || squash(tex)};
    }
    display = display || math.getAttribute('display') === 'block';
  }
  // A formula that cannot be drawn is still said, as its text.
  if (!m && math) tex = squash(tex) || squash(math.textContent).slice(0, 2000);
  if (!m && squash(tex)) m = {tex: squash(tex)};
  if (!m || maths.length >= 5000) return;
  // A wrapper that hides it, for a script of the page's to draw beside, would take the marker too.
  while (node.parentElement && node.parentElement.style.display === 'none' && squash(node.parentElement.textContent) === squash(node.textContent)) node = node.parentElement;
  maths.push({m, display: !!display});
  node.replaceWith(doc.createTextNode('\uE000' + (maths.length - 1) + '\uE001'));
};
all(doc, '.MathJax_Preview, .MathJax, .MathJax_Display, .MathJax_SVG, .MathJax_SVG_Display, .MathJax_CHTML, .MathJax_MathML').forEach(n => {
  // MathJax 2 keeps the source in the script beside what it drew.
  if (all(doc, 'script[type^="math/"]').length) n.remove();
});
all(doc, '.katex-display, .katex, mjx-container').forEach(n => {
  if (!n.isConnected || n.parentElement && n.parentElement.closest('.katex-display, .katex, mjx-container')) return;
  const display = n.classList.contains('katex-display') || n.getAttribute('display') === 'true' || !!n.closest('.katex-display');
  lift(n, n.querySelector('math'), n.getAttribute('data-latex') || '', display);
});
all(doc, 'script[type^="math/"]').forEach(n => lift(n, null, n.textContent, /display/.test(n.type)));
all(doc, '.mwe-math-element').forEach(n => {
  // The element is the maths itself, or wraps it with a picture of it.
  const math = n.localName === 'math' ? n : n.querySelector('math');
  const img = n.querySelector('img');
  let source = img ? img.getAttribute('alt') : '';
  try { source = source || JSON.parse(n.getAttribute('data-mw')).body.extsrc; } catch (e) {}
  const display = !!n.querySelector('.mwe-math-fallback-image-display') || n.classList.contains('mwe-math-element-block');
  lift(n, math, source, display);
});
all(doc, 'math').forEach(n => { if (n.isConnected) lift(n, n, '', false); });

// Listings with line numbers beside them: the numbers are not part of the code.
all(doc, '.gutter, .lineno, .linenos, .line-numbers-rows, .rouge-gutter, .line-numbers-wrapper').forEach(n => n.remove());
all(doc, 'table').forEach(t => {
  const pre = all(t, 'pre');
  if (!pre.length) return;
  const code = pre.filter(p => !/^[\d\s]*$/.test(p.textContent));
  if (code.length === 1 && pre.length === 2) t.replaceWith(code[0]);
});

// What the page does not show is not read. Formulas' hidden copies are left for the maths above.
all(doc, '[data-mm-gone]').forEach(n => { if (!n.querySelector('h1')) n.remove(); });
// The page's own list of its contents: we make ours.
const toItself = a => { const h = a.getAttribute('href') || ''; if (h.startsWith('#')) return true; try { const u = new URL(h, live.baseURI), b = new URL(live.baseURI); return !!u.hash && u.origin === b.origin && u.pathname === b.pathname; } catch (e) { return false; } };
all(doc, 'ul, ol').forEach(list => {
  const items = all(list, 'li');
  if (items.length < 3 || !list.isConnected) return;
  // The link is all of its item (any list inside aside), so that notes with a link back are kept.
  const own = li => squash(Array.from(li.childNodes).filter(n => !/^(ul|ol)$/.test(n.localName)).map(n => n.textContent).join('')).length;
  const linked = items.filter(li => { const a = li.querySelector('a'); return a && toItself(a) && squash(a.textContent).length >= own(li) * 0.8; });
  if (linked.length < items.length * 0.9) return;
  let before = list.previousElementSibling || list.parentElement.previousElementSibling;
  // Its title goes with it, or a lead-in right before it.
  const title = before ? before.textContent.trim() : '';
  if (/^(table of )?contents$|^on this page$/i.test(title) || (before === list.previousElementSibling && title.length < 120 && title.endsWith(':'))) before.remove();
  list.remove();
});

// What is there only for the eye of a machine, or only to jump about the page.
all(doc, '.sr-only, .visually-hidden, .screen-reader-text, .mw-editsection, .navbox, .noprint, button, select, input, textarea, form[role=search], nav, figure [role=tab], figure [role=tablist]').forEach(n => { if (!n.querySelector('article, h1')) n.remove(); });
all(doc, '[aria-hidden="true"]').forEach(n => { if (!/^(td|th)$/.test(n.localName) && n.textContent.length < 200 && !n.querySelector('img')) n.remove(); });
all(doc, 'a').forEach(a => { if (/^[#¶§🔗\u200b]*$/u.test(a.textContent.trim()) && !a.querySelector('img') && (a.getAttribute('href') || '').includes('#')) a.remove(); });

// Pictures that load late: find the real address, at a width of about 1600 at most.
const fromSet = set => {
  const found = [];
  for (const m of (set || '').matchAll(/\s*(\S*[^\s,])(?:\s+(\d+(?:\.\d+)?)([wx]))?\s*(?:,|$)/g)) found.push({u: m[1], w: m[2] ? (m[3] === 'x' ? m[2] * 800 : +m[2]) : 0});
  found.sort((a, b) => a.w - b.w);
  const under = found.filter(f => f.w <= 1700);
  return found.length ? (under.length ? under[under.length - 1] : found[0]).u : '';
};
const real = u => u && !/^(data|blob|about):/i.test(u.trim()) ? abs(u.trim()) : '';
all(doc, 'noscript').forEach(n => {
  const inside = new DOMParser().parseFromString(n.textContent, 'text/html').querySelector('img');
  const before = n.previousElementSibling;
  if (inside) {
    const lazy = before && (before.localName === 'img' ? before : before.querySelector('img'));
    // Only a stand-in that has no picture of its own gives way to it.
    if (lazy && real(lazy.getAttribute('src'))) n.remove();
    else {
      if (lazy) before.remove();
      n.replaceWith(doc.importNode(inside, false));
    }
  } else n.remove();
});
all(doc, 'img').forEach(img => {
  const get = k => img.getAttribute(k);
  const pic = img.closest('picture');
  let url = '';
  const sets = [get('data-srcset'), get('data-lazy-srcset'), get('srcset')];
  if (pic) all(pic, 'source').forEach(s => { if (!s.type || /png|jpe?g|webp|gif|avif|svg/.test(s.type)) sets.push(s.getAttribute('data-srcset') || s.getAttribute('srcset')); });
  for (const s of sets) if (!url && s) url = real(fromSet(s));
  for (const k of ['data-src', 'data-lazy-src', 'data-original', 'data-actualsrc', 'src']) if (!url) url = real(get(k));
  const size = (k, n) => parseInt(get(k), 10) || parseInt(get(n), 10) || 0;
  const w = size('width', 'data-mm-w'), h = size('height', 'data-mm-h');
  const small = (w && w < 50) || (h && h < 50);
  if (!url || small) { img.remove(); return; }
  img.setAttribute('src', url);
  img.removeAttribute('srcset');
  img.setAttribute('data-mm-w', w);
  img.setAttribute('data-mm-h', h);
});

// Readability drops what is hidden from screen readers, and an empty corner of a table with it,
// which would move the headings along by one.
all(doc, 'td[aria-hidden], th[aria-hidden]').forEach(c => c.removeAttribute('aria-hidden'));

// Before Readability, which throws scripts away.
let walled = false;
for (const s of all(live, 'script[type="application/ld+json"]').slice(0, 20)) {
  if (/"isAccessibleForFree"\s*:\s*"?false/i.test(s.textContent)) walled = true;
}
const meta = name => { const m = live.querySelector(`meta[property="${name}"], meta[name="${name}"]`); return m ? m.getAttribute('content') || '' : ''; };

let found = null;
try { found = new Readability(doc, {serializer: el => el, maxElemsToParse: 150000}).parse(); } catch (e) {}
if (!found || !found.content) return JSON.stringify({ready: live.readyState, chars: 0});
const root = found.content;
const chars = squash(root.textContent).length;
const links = all(root, 'a').reduce((n, a) => n + squash(a.textContent).length, 0);
if (!walled && chars < 3000) {
  walled = all(live, '[class*="paywall" i], [id*="paywall" i]').some(n => /(subscribe|sign in|log in|become a (paid )?(member|subscriber))[^.]{0,40}(to (continue|keep) reading|to read (the )?(rest|full))|this post is for (paid|paying) subscribers/i.test(n.textContent));
}

// The result as blocks of runs.
const blocks = [];
let runs = [], budget = 5200000;
const full = () => blocks.length >= 20000 || budget <= 0;
const tidy = list => {
  const out = [];
  let space = true;
  for (const r of list) {
    if (r.x !== undefined) {
      let x = r.x.replace(/[\s\u00a0]+/g, ' ');
      if (space) x = x.replace(/^ /, '');
      if (!x) continue;
      space = x.endsWith(' ');
      out.push(Object.assign({}, r, {x}));
    } else { space = false; out.push(r); }
  }
  const last = out[out.length - 1];
  if (last && last.x !== undefined) { last.x = last.x.replace(/ $/, ''); if (!last.x) out.pop(); }
  return out;
};
const push = b => { if (!full()) blocks.push(b); };
// What the text now being gathered will be.
const flush = as => {
  const r = tidy(runs);
  runs = [];
  if (!r.length) return;
  push(Object.assign({r}, as.kind));
  if (as.kind.t === 'li') as.kind = {t: 'p'};
};
const text = (s, style) => {
  const parts = s.split(/\uE000(\d+)\uE001/);
  parts.forEach((part, i) => {
    if (i % 2) { const m = maths[+part]; if (m) runs.push(Object.assign({}, style, {m: m.m, shown: m.display})); }
    else if (part && budget > 0) { budget -= part.length; runs.push(Object.assign({}, style, {x: part})); }
  });
};
const BLOCKY = 'p,div,ul,ol,table,pre,blockquote,figure,h1,h2,h3,h4,h5,h6,section,article,dl,hr';
const picture = (img, caption) => push({t: 'img', u: img.getAttribute('src') || '', alt: squash(img.getAttribute('alt')), w: +img.getAttribute('data-mm-w') || 0, h: +img.getAttribute('data-mm-h') || 0, c: caption || []});
const inlineRuns = el => {
  const keep = runs;
  runs = [];
  const state = {kind: {t: 'p'}};
  el.childNodes.forEach(n => walk(n, {}, state, 0, true));
  const out = tidy(runs);
  runs = keep;
  return out;
};
let deep = 0;
const walk = (node, style, as, lists, inline) => {
  if (full()) return;
  if (node.nodeType === 3) {
    // Display maths standing alone in a paragraph is a block of its own.
    text(node.data, style);
    return;
  }
  if (node.nodeType !== 1 || ++deep > 200) return;
  const tag = node.localName, from = blocks.length;
  const kids = (s = style, a = as, l = lists) => node.childNodes.forEach(n => walk(n, s, a, l, inline));
  const own = (kind, l = lists) => { flush(as); const a = {kind}; node.childNodes.forEach(n => walk(n, style, a, l, inline)); flush(a); };
  const styled = o => kids(Object.assign({}, style, o));
  if (tag === 'script' || tag === 'style' || tag === 'iframe' || tag === 'svg' || tag === 'template' || tag === 'video' || tag === 'audio' || tag === 'object' || tag === 'canvas') {}
  else if (tag === 'br') text(' ', style);
  else if (tag === 'strong' || tag === 'b') styled({b: 1});
  else if (tag === 'em' || tag === 'i' || tag === 'cite') styled({i: 1});
  else if (tag === 'code' || tag === 'kbd' || tag === 'samp' || tag === 'tt') styled({c: 1});
  else if (tag === 'sup') styled({sup: 1});
  else if (tag === 'sub') styled({sub: 1});
  else if (tag === 'a') { const href = node.getAttribute('href'); styled(href ? {a: abs(href)} : {}); }
  else if (inline) { if (tag !== 'img') { const apart = node.matches(BLOCKY + ',li') || node.hasAttribute('data-mm-b'); if (apart) text(' ', style); kids(); if (apart) text(' ', style); } }
  else if (tag === 'img') { flush(as); picture(node); }
  else if (/^h[1-6]$/.test(tag)) own({t: 'h', l: +tag[1]});
  else if (tag === 'pre') {
    flush(as);
    const c = node.cloneNode(true);
    all(c, 'br').forEach(b => b.replaceWith('\n'));
    // Some put each line in an element of its own with nothing between.
    all(c, 'div, li').forEach(d => { if (!d.textContent.endsWith('\n')) d.append('\n'); });
    const x = c.textContent.replace(/\uE000(\d+)\uE001/g, (_, i) => maths[+i] ? (maths[+i].m.tex || maths[+i].m.x) : '').slice(0, budget);
    budget -= x.length;
    push({t: 'code', x});
  }
  else if (tag === 'ul' || tag === 'ol') {
    flush(as);
    let n = parseInt(node.getAttribute('start'), 10);
    if (!(n >= 0)) n = 1;
    node.childNodes.forEach(c => {
      if (c.nodeType === 1 && c.localName === 'li') {
        const a = {kind: {t: 'li', d: Math.min(lists, 8), n: tag === 'ol' ? n++ : null}};
        c.childNodes.forEach(g => walk(g, style, a, lists + 1, false));
        flush(a);
      } else walk(c, style, as, lists, false);
    });
  }
  else if (tag === 'blockquote') own({t: 'q', d: as.kind.t === 'q' ? as.kind.d + 1 : 0});
  else if (tag === 'hr') { flush(as); push({t: 'hr'}); }
  else if (tag === 'figure' && !node.querySelector('pre, table') && node.querySelector('img')) {
    flush(as);
    const cap = node.querySelector('figcaption');
    const caption = cap ? inlineRuns(cap) : [];
    const imgs = all(node, 'img');
    imgs.forEach((img, i) => picture(img, i === imgs.length - 1 ? caption : []));
    all(node, 'p[data-mm-note]').forEach(p => push({t: 'p', as: 'cap', r: inlineRuns(p)}));
    all(node, 'figcaption').slice(1).forEach(c => push({t: 'p', as: 'cap', r: inlineRuns(c)}));
  }
  else if (tag === 'table') {
    flush(as);
    const rows = Array.from(node.rows);
    // A table used to lay out the page is read as what is in it.
    const layout = node.getAttribute('role') === 'presentation' || node.querySelector('table, pre, ul, ol, h1, h2, h3, figure') || rows.every(r => r.cells.length < 2);
    if (layout) rows.forEach(r => Array.from(r.cells).forEach(c => { const a = {kind: {t: 'p'}}; c.childNodes.forEach(n => walk(n, style, a, lists, false)); flush(a); }));
    else {
      const caption = node.caption ? inlineRuns(node.caption) : [];
      if (caption.length) push({t: 'p', r: caption});
      push({t: 'table', rows: rows.slice(0, 500).map(r => ({h: r.parentElement.localName === 'thead' || Array.from(r.cells).every(c => c.localName === 'th'), c: Array.from(r.cells).slice(0, 50).map(inlineRuns), s: Array.from(r.cells).slice(0, 50).map(c => [c.colSpan, c.rowSpan, c.getAttribute('data-mm-al') || ''])}))});
      all(node, 'img').forEach(img => { if ((+img.getAttribute('data-mm-w') || 0) >= 200) picture(img); });
    }
  }
  else if (tag === 'p' || tag === 'div' || tag === 'section' || tag === 'article' || tag === 'main' || tag === 'header' || tag === 'footer' || tag === 'aside' || tag === 'figcaption' || tag === 'figure' || tag === 'dl' || tag === 'dt' || tag === 'dd' || tag === 'li' || tag === 'details' || tag === 'summary' || tag === 'center') {
    // Inside a quote or a list item, paragraphs stay part of it.
    const kind = as.kind.t === 'q' || as.kind.t === 'li' ? as.kind : null;
    flush(as);
    if (kind && kind.t === 'q') as.kind = kind;
    kids();
    flush(as);
  }
  // A span the page sets on a line of its own is a line of its own here, but not inside a heading
  // or a sentence, where only the space is kept.
  else if (node.hasAttribute('data-mm-b')) {
    const up = node.parentElement;
    if (up && (up.closest('h1, h2, h3, h4, h5, h6, a, li, td, th, dd, dt, [data-mm-p]') || (up.localName === 'span' && !up.hasAttribute('data-mm-b')))) { text(' ', style); kids(); text(' ', style); }
    else { flush(as); kids(); flush(as); }
  }
  else kids();
  deep--;
  // A caption of a table or of a figure of words is set as one, and in such a figure a short line
  // right before a much longer one is its label.
  if (tag === 'figcaption') for (const b of blocks.slice(from)) { if (b.t === 'p') b.as = 'cap'; }
  if (tag === 'figure') {
    const length = b => b.r ? b.r.reduce((n, r) => n + (r.x || '').length, 0) : (b.x || '').length;
    blocks.slice(from).forEach((b, i) => {
      const next = blocks[from + i + 1];
      if (b.t === 'p' && !b.as && next && next.as !== 'cap' && length(b) <= 40 && length(next) > 2 * length(b) && /^[A-Z](.*[^.!?:,;\u201d"])?$/.test(b.r.map(r => r.x || '').join(''))) b.as = 'label';
    });
  }
};
const top = {kind: {t: 'p'}};
walk(root, {}, top, 0, false);
flush(top);

// Display maths that makes up its whole block, or breaks it in two.
const out = [];
for (const b of blocks) {
  if (!b.r || !b.r.some(r => r.shown)) { out.push(b); continue; }
  let held = [];
  const rest = () => { const r = tidy(held); if (r.some(x => x.m || /[\p{L}\p{N}]/u.test(x.x))) out.push(Object.assign({}, b, {r})); else if (r.length && out.length) {} held = []; };
  for (const r of b.r) {
    if (r.shown) { rest(); out.push({t: 'math', m: r.m}); } else held.push(r);
  }
  rest();
}

return JSON.stringify({
  ready: live.readyState, chars, links,
  article: {
    title: found.title || live.title, byline: found.byline, site: found.siteName || meta('og:site_name'),
    published: found.publishedTime, lang: found.lang || live.documentElement.lang,
    leadSrc: abs(meta('og:image') || meta('twitter:image') || ''), cut: walled, blocks: out
  }
});
