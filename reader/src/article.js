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

// What is there only for the eye of a machine, or only to jump about the page.
all(doc, '.sr-only, .visually-hidden, .screen-reader-text, .mw-editsection, .navbox, .noprint, button, select, input, textarea, form[role=search], nav').forEach(n => { if (!n.querySelector('article, h1')) n.remove(); });
all(doc, '[aria-hidden="true"]').forEach(n => { if (n.textContent.length < 200 && !n.querySelector('img')) n.remove(); });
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
  const tag = node.localName;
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
  else if (inline) { if (tag !== 'img') { kids(); if (node.matches(BLOCKY + ',li')) text(' ', style); } }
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
      push({t: 'table', rows: rows.slice(0, 500).map(r => ({h: r.parentElement.localName === 'thead' || Array.from(r.cells).every(c => c.localName === 'th'), c: Array.from(r.cells).slice(0, 50).map(inlineRuns)}))});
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
  else kids();
  deep--;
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
