(() => {
  // Runs in Rouge's isolated JS world: shares the page DOM, not its globals; only host hears rouge.post.
  let told = { annotating: false, version: 0, latest: 0, threads: [], drafts: [], hovered: null, filter: null };
  let card = null, drag = null, pointed = null, counted = '', revealed = null, here = null, queued = false;
  const markers = new Map();
  const tell = (foxfire, fields) => rouge.post(JSON.stringify({ foxfire, ...fields }));

  const host = document.createElement('foxfire-annotator');
  const baseStyle = 'all:initial;position:absolute;left:0;top:0;width:0;height:0;z-index:2147483647;';
  host.style.cssText = baseStyle;
  const root = host.attachShadow({ mode: 'closed' });
  const ours = (e) => e.composedPath().includes(host);

  const h = (tag, cls, ...children) => {
    const node = document.createElement(tag);
    if (cls) node.className = cls;
    if (tag === 'button') node.type = 'button';
    for (const child of children) if (child != null && child !== false && child !== '') node.append(child);
    return node;
  };
  const btn = (label, action, cls = '') => {
    const node = h('button', cls, label);
    node.addEventListener('click', (e) => { e.stopPropagation(); action(); });
    return node;
  };
  const lead = (bold, rest) => h('span', null, h('b', null, bold), rest);
  const setBox = (el, r) => Object.assign(el.style, { left: `${r.x}px`, top: `${r.y}px`, width: `${r.width}px`, height: `${r.height}px` });
  const clamp = (v, lo, hi) => Math.min(Math.max(v, lo), hi);
  const pct = (f) => `${Math.round(f * 100)}%`;
  const squash = (s, n) => {
    const t = (s || '').replace(/\s+/g, ' ').trim();
    return t.length > n ? `${t.slice(0, n - 1).trimEnd()}…` : t;
  };

  const style = h('style', null, `
    :host{all:initial;--fg:var(--rouge-text,#f2eee5);--fg2:var(--rouge-text-secondary,#b2ab9f);--mu:var(--rouge-text-muted,#8d867a);
      --ac:var(--rouge-accent,#ecbf30);--af:var(--rouge-accent-foreground,#141311);--el:var(--rouge-elevated,#211f1b);
      --bd:var(--rouge-border,#423e36);--ok:var(--rouge-positive,#86c674);--fn:var(--rouge-font,system-ui,sans-serif);
      --dur:var(--rouge-pace-enter-duration,.11s);--ease:var(--rouge-pace-enter,ease-out)}
    *{box-sizing:border-box}
    .layer,.fixed{position:absolute;left:0;top:0;width:0;height:0;font:400 13px/20px var(--fn);color:var(--fg);-webkit-font-smoothing:antialiased}
    .fixed{position:fixed}
    .glass{color:var(--fg);background:var(--rouge-glass-tint,rgba(33,31,27,.86));-webkit-backdrop-filter:blur(var(--rouge-glass-blur,10px)) saturate(1.8);
      backdrop-filter:blur(var(--rouge-glass-blur,10px)) saturate(1.8);box-shadow:0 0 0 .5px rgba(0,0,0,.45),0 12px 32px -10px rgba(0,0,0,.38),0 2px 8px -2px rgba(0,0,0,.14)}
    .ring,.guide,.readout{position:fixed;display:none;pointer-events:none}
    .ring.on,.guide.on,.readout.on{display:block}
    .ring{border-radius:6px;box-shadow:0 0 0 1.5px rgba(22,28,24,.78),0 0 0 3px rgba(255,255,255,.75)}
    .ring.lock{box-shadow:0 0 0 2px var(--ac),0 0 0 6px color-mix(in srgb,var(--ac) 20%,transparent);background:color-mix(in srgb,var(--ac) 6%,transparent)}
    .ring .tag{position:absolute;left:-1.5px;bottom:calc(100% + 8px);height:22px;padding:0 8px;border-radius:7px;font-size:11.5px;line-height:22px;white-space:nowrap;max-width:280px;overflow:hidden;text-overflow:ellipsis}
    .ring.low .tag{bottom:auto;top:calc(100% + 8px)}
    .ring.lock .tag{display:none}
    .tag b,.head b,.who b{font-weight:600}
    .guide{background:rgba(22,34,27,.28)}
    .readout{height:22px;padding:0 7px;border-radius:7px;font:500 11px/22px var(--rouge-font-code,ui-monospace,monospace);white-space:nowrap}
    .region,.ghost{position:absolute;border-radius:6px;pointer-events:none}
    .region{border:1.5px solid var(--ac);background:color-mix(in srgb,var(--ac) 9%,transparent)}
    .region.draft{border-style:dashed;background:color-mix(in srgb,var(--ac) 6%,transparent)}
    .region.addressed{border-color:var(--ok);background:color-mix(in srgb,var(--ok) 7%,transparent)}
    .region.hot{box-shadow:0 0 0 4px color-mix(in srgb,var(--ac) 28%,transparent)}
    .ghost{border:1.5px dashed var(--mu)}
    .pin{position:absolute;display:flex;align-items:center;height:22px;max-width:22px;border:0;padding:0;border-radius:11px;background:var(--ac);color:var(--af);
      font:600 11px/22px var(--fn);box-shadow:0 0 0 1.5px #fff,0 3px 10px -2px rgba(0,0,0,.35);overflow:hidden;white-space:nowrap;cursor:pointer;
      transform:translate(-11px,-11px);transition:max-width var(--dur) var(--ease)}
    .pin>b{width:22px;height:22px;flex:none;display:grid;place-items:center;font-weight:600}
    .pin>span{padding-right:10px;font-weight:500;opacity:0}
    .pin:hover,.pin.peek{max-width:280px;z-index:3}
    .pin:hover>span,.pin.peek>span{opacity:1}
    .pin.left{flex-direction:row-reverse;transform:translate(calc(-100% + 11px),-11px)}
    .pin.left>span{padding:0 0 0 10px}
    .pin.sent,.pin.plain{background:var(--el);color:var(--fg2)}
    .pin.sent{animation:waiting 1.4s ease-in-out infinite}
    .pin.addressed{background:var(--el);color:var(--ok);box-shadow:0 0 0 1px color-mix(in srgb,var(--ok) 50%,var(--bd)),0 3px 10px -2px rgba(0,0,0,.3)}
    .pin.question::after{content:"";position:absolute;right:0;top:0;width:7px;height:7px;border-radius:4px;background:var(--rouge-info,#70b2e0);box-shadow:0 0 0 1.5px #fff}
    .pin.outdated{background:#fffdf6;color:#5d6b62;outline:1.5px dashed var(--mu);outline-offset:-1.5px}
    .pin.dim{opacity:.28}
    @keyframes waiting{50%{box-shadow:0 0 0 1.5px #fff,0 0 0 5px color-mix(in srgb,var(--ac) 35%,transparent),0 3px 10px -2px rgba(0,0,0,.35)}}
    .card{position:fixed;width:320px;border-radius:var(--rouge-radius-floating,12px);padding-bottom:6px;z-index:5;transform-origin:var(--ox,24px) var(--oy,0);
      opacity:0;transform:scale(.98);transition:opacity var(--dur) var(--ease),transform var(--dur) var(--ease)}
    .card.on{opacity:1;transform:none}
    .head{display:flex;align-items:center;gap:7px;padding:10px 12px 0;font-size:12px;line-height:16px;color:var(--fg2);min-width:0;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
    .quote{margin:8px 12px 0;padding-left:9px;border-left:2px solid color-mix(in srgb,var(--ac) 75%,transparent);color:var(--fg2);font-size:12.5px;line-height:18px;
      display:-webkit-box;-webkit-line-clamp:2;-webkit-box-orient:vertical;overflow:hidden}
    textarea{display:block;width:100%;resize:none;padding:7px 12px 2px;border:0;outline:0;background:none;color:var(--fg);font:400 14px/21px var(--fn);min-height:52px;max-height:180px}
    textarea::placeholder{color:var(--mu)}
    .foot{display:flex;align-items:center;gap:6px;padding:4px 8px 2px 12px}
    .hint{flex:1;display:flex;gap:5px;align-items:center;font-size:11px;color:var(--mu);white-space:nowrap}
    .key{display:inline-block;font:500 11px/16px var(--fn);color:var(--mu);border:1px solid var(--bd);border-radius:4px;padding:0 4px;min-width:18px;text-align:center}
    button{font:500 12px/24px var(--fn);height:24px;padding:0 9px;border:0;border-radius:7px;cursor:pointer;color:var(--fg2);background:none}
    button:hover{color:var(--fg);background:color-mix(in srgb,var(--fg) 8%,transparent)}
    button.primary{background:var(--ac);color:var(--af)}
    button.primary:hover{background:color-mix(in srgb,var(--ac) 88%,var(--fg))}
    button.danger:hover{color:var(--rouge-destructive,#ff7a6b)}
    .entry{display:flex;gap:9px;padding:8px 12px 4px}
    .avatar{width:20px;height:20px;border-radius:10px;flex:none;display:grid;place-items:center;margin-top:1px;font:600 10px/20px var(--fn);
      background:color-mix(in srgb,var(--fg) 12%,transparent);color:var(--fg2)}
    .avatar.agent{background:var(--ac);color:var(--af)}
    .who{font-size:12px;line-height:16px;color:var(--mu)}
    .who b{color:var(--fg)}
    .said{font-size:13px;line-height:19px;white-space:pre-wrap;overflow-wrap:anywhere}
    .said.none{color:var(--mu)}
    .state{display:flex;align-items:center;gap:7px;margin:6px 12px 2px;padding:6px 8px;border-radius:7px;font-size:12px;line-height:16px;
      background:color-mix(in srgb,var(--fg) 5%,transparent);color:var(--fg2)}
    .state.addressed{color:var(--ok);background:color-mix(in srgb,var(--ok) 10%,transparent)}
    .state.question{color:var(--ac);background:color-mix(in srgb,var(--ac) 10%,transparent)}
    .actions{display:flex;gap:6px;justify-content:flex-end;padding:8px 10px 2px}
  `);
  const regions = h('div'), pins = h('div'), tag = h('span', 'tag glass'), ring = h('div', 'ring', tag);
  const across = h('div', 'guide'), down = h('div', 'guide'), readout = h('div', 'readout glass');
  const layer = h('div', 'layer', regions, pins), fixed = h('div', 'fixed', ring, across, down, readout);
  const cursor = h('style', null, 'html[data-foxfire-annotating] *{cursor:default!important}html[data-foxfire-annotating] :is(svg,svg *,canvas,img,video){cursor:crosshair!important}');
  for (const t of ['click', 'pointerdown', 'pointerup', 'mousedown', 'mouseup', 'keydown', 'keyup', 'keypress', 'input', 'wheel']) {
    root.addEventListener(t, (e) => e.stopPropagation());
  }

  const TEXTY = /^(h[1-6]|p|li|figcaption|blockquote|dt|dd|label|td|th)$/;
  const LANDMARK = /^(section|header|footer|nav|main|form|figure|article|aside)$/;
  const GRAPHIC = 'svg,canvas,img,video,picture';
  const KINDS = {
    a: 'Link', button: 'Button', input: 'Field', select: 'Menu', textarea: 'Field', label: 'Label', summary: 'Summary',
    img: 'Image', svg: 'Graphic', canvas: 'Graphic', video: 'Video', picture: 'Image', p: 'Text', li: 'List item',
    dt: 'Term', dd: 'Definition', blockquote: 'Quote', pre: 'Code', figcaption: 'Caption', th: 'Column', td: 'Cell',
    table: 'Table', article: 'Card', nav: 'Navigation', header: 'Header', footer: 'Footer', section: 'Section',
    figure: 'Figure', aside: 'Aside', main: 'Main', form: 'Form', ul: 'List', ol: 'List', span: 'Text', div: 'Group',
  };
  const ROLES = { button: 'Button', link: 'Link', heading: 'Heading', img: 'Image', listitem: 'List item', tab: 'Tab', switch: 'Switch' };
  const PICK = `${Object.keys(KINDS).filter((k) => !/^(span|div|table|ul|ol|picture)$/.test(k)).join(',')},h1,h2,h3,h4,h5,h6,[role],[id]`;

  const meaningful = (el, exact) => {
    if (!(el instanceof Element) || el === document.documentElement || el === document.body) return null;
    if (exact) return el;
    const svg = el.closest('svg');
    if (svg) return svg.ownerSVGElement || svg;
    const picked = el.closest(PICK);
    return picked && picked !== document.body ? picked : el;
  };
  const nameOf = (n) => n.getAttribute('aria-label') || n.getAttribute('alt') || n.getAttribute('title')
    || (n.localName === 'svg' ? n.querySelector('title')?.textContent : '') || n.innerText || n.textContent || '';
  const kindOf = (n) => ROLES[n.getAttribute('role')] || (/^h[1-6]$/.test(n.localName) ? 'Heading' : KINDS[n.localName]) || 'Element';
  const textOf = (n) => (LANDMARK.test(n.localName) ? '' : squash(nameOf(n), 32));
  const labelOf = (n) => (textOf(n) ? `${kindOf(n)} “${textOf(n)}”` : kindOf(n));
  const labelView = (n) => lead(kindOf(n), textOf(n) ? ` “${textOf(n)}”` : '');
  const tagOf = (n) => `<${n.localName}${n.id ? ` id="${n.id}"` : ''}${n.getAttribute('class')?.trim() ? ` class="${squash(n.getAttribute('class'), 60)}"` : ''}>`;
  const selectorOf = (n) => {
    const parts = [];
    for (let at = n; at && at !== document.documentElement; at = at.parentElement) {
      if (at === document.body) { parts.unshift('body'); break; }
      if (at.id && document.querySelectorAll(`#${CSS.escape(at.id)}`).length === 1) { parts.unshift(`#${CSS.escape(at.id)}`); break; }
      const same = at.parentElement ? [...at.parentElement.children].filter((s) => s.localName === at.localName) : [];
      parts.unshift(at.localName + (same.length > 1 ? `:nth-of-type(${same.indexOf(at) + 1})` : ''));
    }
    return parts.join(' > ') || 'html';
  };
  const find = (sel) => { try { return document.querySelector(sel); } catch { return null; } };
  const boxOf = (n) => {
    let r = n.getBoundingClientRect();
    if (TEXTY.test(n.localName)) {
      const range = document.createRange();
      range.selectNodeContents(n);
      const w = range.getBoundingClientRect();
      if (w.width && w.height) r = w;
    }
    return r;
  };
  const anchorOf = (node, target) => ({ selector: selectorOf(node), element: tagOf(node), label: labelOf(node), quote: squash(nameOf(node), 160), target });
  const graphicOf = (t) => (t instanceof Element ? t.closest(GRAPHIC) : null);
  const fraction = (g, x, y) => {
    const r = g.getBoundingClientRect();
    return [clamp((x - r.left) / (r.width || 1), 0, 1), clamp((y - r.top) / (r.height || 1), 0, 1)];
  };
  const onDoc = (r) => new DOMRect(r.x + scrollX, r.y + scrollY, r.width, r.height);
  const subRect = (r, [l, t, ri, b]) => new DOMRect(r.x + r.width * l, r.y + r.height * t, r.width * (ri - l), r.height * (b - t));
  const outline = (cls, r) => { const n = h('div', cls); setBox(n, r); return n; };

  const show = (node, locked) => {
    if (!node) { ring.className = 'ring'; pointed = null; return; }
    const r = boxOf(node), pad = 4;
    const rad = TEXTY.test(node.localName) ? 3 : (parseFloat(getComputedStyle(node).borderTopLeftRadius) || 0);
    setBox(ring, new DOMRect(r.left - pad, r.top - pad, r.width + pad * 2, r.height + pad * 2));
    ring.style.borderRadius = `${Math.min(rad + pad, (r.height + pad * 2) / 2)}px`;
    if (node !== pointed) tag.replaceChildren(labelView(node));
    pointed = node;
    ring.className = `ring on${locked ? ' lock' : ''}${r.top < 36 ? ' low' : ''}`;
  };

  const guides = (g, e) => {
    for (const n of [across, down, readout]) n.classList.toggle('on', Boolean(g));
    if (!g) return;
    const r = g.getBoundingClientRect(), [x, y] = fraction(g, e.clientX, e.clientY);
    setBox(across, new DOMRect(e.clientX, r.top, 1, r.height));
    setBox(down, new DOMRect(r.left, e.clientY, r.width, 1));
    readout.textContent = `${pct(x)} · ${pct(y)}`;
    Object.assign(readout.style, { left: `${e.clientX + 12}px`, top: `${e.clientY + 12}px` });
  };

  const placeOf = (anchor, node = find(anchor.selector)) => {
    if (!node) return null;
    const rect = boxOf(node);
    if (!rect.width && !rect.height) return null;
    const box = onDoc(rect), t = anchor.target || { kind: 'element' };
    if (t.kind === 'point') return { node, box, pin: { x: box.x + box.width * t.at[0], y: box.y + box.height * t.at[1] } };
    if (t.kind === 'region') { const region = subRect(box, t.region); return { node, box, region, pin: region }; }
    return { node, box, pin: { x: box.right, y: box.y } };
  };

  const latest = () => told.version === told.latest;
  const COUNTED = ['addressed', 'question', 'outdated', 'sent'];
  const isOutdated = (pin, node) => latest() && pin.version < told.latest
    && !/^(addressed|resolved|staged)$/.test(pin.status)
    && (!node || (Boolean(pin.anchor.quote) && squash(nameOf(node), 160) !== pin.anchor.quote));
  const groupOf = (pin, node) => (isOutdated(pin, node) ? 'outdated' : pin.status);
  const pinsOf = () => {
    const threads = told.threads.filter((t) => latest() || t.version <= told.version).map((t) => ({ ...t, note: t.entries[0]?.note || '' }));
    return latest() ? [...threads, ...told.drafts.filter((d) => !d.followUp).map((d) => ({ ...d, status: 'staged', entries: [] }))] : threads;
  };
  const locatePin = (num) => {
    const pin = pinsOf().find((p) => p.number === num);
    const place = pin && placeOf(pin.anchor);
    return place ? { pin, place } : null;
  };

  const close = () => {
    card?.remove();
    card = drag = null;
    render();
    if (!told.annotating) show(null);
  };
  const open = (rect, ...children) => {
    close();
    const node = h('div', 'card glass', ...children);
    root.append(node);
    const w = 320, m = 10, left = clamp(rect.left, m, innerWidth - w - m), ht = node.offsetHeight;
    const fits = rect.bottom + 12 + ht <= innerHeight - m;
    Object.assign(node.style, { left: `${left}px`, top: `${fits ? rect.bottom + 12 : Math.max(m, rect.top - ht - 12)}px` });
    node.style.setProperty('--ox', `${clamp(rect.left + Math.min(rect.width, 48) / 2 - left, 16, w - 16)}px`);
    node.style.setProperty('--oy', fits ? '0px' : '100%');
    requestAnimationFrame(() => node.classList.add('on'));
    return (card = node);
  };

  const openNote = ({ rect, head, quote, text = '', placeholder, save, remove, saveLabel, hint }) => {
    const area = h('textarea');
    Object.assign(area, { placeholder, value: text, rows: 2 });
    const grow = () => { area.style.height = 'auto'; area.style.height = `${Math.min(180, area.scrollHeight)}px`; };
    const done = () => { save(area.value.trim()); close(); };
    area.addEventListener('input', grow);
    area.addEventListener('keydown', (e) => {
      if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) { e.preventDefault(); done(); }
      else if (e.key === 'Escape') { e.preventDefault(); close(); }
    });
    const foot = h('div', 'foot',
      h('span', 'hint', h('span', 'key', '↵'), hint, h('span', 'key', 'esc')),
      remove && btn('Remove', () => { remove(); close(); }, 'danger'),
      btn(saveLabel, done, 'primary'));
    open(rect, h('div', 'head', head), quote && h('div', 'quote', quote), area, foot);
    grow();
    area.focus();
    area.setSelectionRange(area.value.length, area.value.length);
  };

  const compose = (node, target, rect) => {
    const anchor = anchorOf(node, target), on = ` on ${kindOf(node).toLowerCase()} · `;
    const head = target.kind === 'element' ? labelView(node)
      : target.kind === 'point' ? lead('Point', `${on}${pct(target.at[0])}, ${pct(target.at[1])}`)
        : lead('Region', `${on}${pct(target.region[0])}–${pct(target.region[2])}`);
    if (target.kind === 'element') show(node, true);
    openNote({
      rect, head, quote: target.kind === 'element' ? anchor.quote : '',
      placeholder: 'Comment, or leave empty to just mention it', saveLabel: 'Add', hint: 'adds it to your message',
      save: (note) => tell('comment', { anchor, note }),
    });
  };

  const STATES = {
    sent: ['', 'Sent. Waiting for the agent'],
    addressed: ['addressed', 'Addressed'],
    question: ['question', 'The agent replied. Needs your call'],
    outdated: ['', 'What you commented on has changed since'],
    resolved: ['addressed', 'Resolved'],
  };

  const openPin = (pin, rect) => {
    if (pin.status === 'staged') {
      return openNote({
        rect, head: h('span', null, pin.anchor.label), text: pin.note,
        placeholder: 'Comment, or leave empty to just mention it', saveLabel: 'Save', hint: 'to save',
        save: (note) => tell('edit', { number: pin.number, note }),
        remove: () => tell('remove', { number: pin.number }),
      });
    }
    const node = find(pin.anchor.selector), status = latest() ? groupOf(pin, node) : 'plain';
    const resolve = (resolved) => () => { tell('resolve', { number: pin.number, resolved }); close(); };
    const entries = pin.entries.map((e) => {
      const a = e.author === 'agent';
      const who = lead(a ? 'Agent' : 'You', ` · ${a ? 'in' : 'on'} v${e.version}`);
      who.className = 'who';
      return h('div', 'entry', h('span', a ? 'avatar agent' : 'avatar', a ? 'A' : 'Y'),
        h('div', null, who, h('div', e.note ? 'said' : 'said none', e.note || (a ? 'Done.' : 'Mentioned without a note'))));
    });
    const [kind, words] = STATES[status] || STATES.sent;
    const answered = [...pin.entries].reverse().find((e) => e.author === 'agent');
    const banner = status === 'plain' ? h('div', 'state', `Viewing v${told.version}, the version this was written on`)
      : h('div', `state ${kind}`, words + (status === 'addressed' && answered ? ` in v${answered.version}` : status === 'outdated' ? ` v${pin.version}` : ''));
    const pending = told.drafts.some((d) => d.followUp && d.number === pin.number) && h('div', 'state', 'Your reply is waiting in your message');
    const reply = () => openNote({
      rect, head: lead(`Reply to ${pin.number}`, ` · ${pin.anchor.label}`),
      placeholder: 'Reply, then send it with your message', saveLabel: 'Add', hint: 'adds it to your message',
      save: (note) => tell('reply', { number: pin.number, note }),
    });
    const actions = status === 'addressed' ? [btn('Reopen', resolve(false)), btn('Resolve', resolve(true), 'primary')]
      : status === 'question' ? [btn('Resolve', resolve(true)), btn('Reply', reply, 'primary')]
        : status === 'outdated' ? [btn('Resolve', resolve(true)), node && btn(`Ask again on v${told.latest}`, () => { tell('resolve', { number: pin.number, resolved: true }); compose(node, { kind: 'element' }, node.getBoundingClientRect()); }, 'primary')]
          : [btn('Close', close)];
    open(rect, ...entries, banner, pending, h('div', 'actions', ...actions));
    const place = placeOf(pin.anchor, node);
    if (place && (pin.anchor.target || {}).kind !== 'region') show(place.node, true);
  };

  // Reuse marker DOM nodes across renders so pointer hover never flickers.
  const markerFor = (number) => {
    let m = markers.get(number);
    if (m) return m;
    m = h('button', 'pin', h('b'), h('span'));
    m.addEventListener('click', (e) => { e.stopPropagation(); openPin(m.pin, m.getBoundingClientRect()); });
    m.addEventListener('mouseenter', () => { here = number; tell('hover', { number }); });
    m.addEventListener('mouseleave', () => { if (here === number) here = null; tell('hover', { number: null }); });
    markers.set(number, m);
    pins.append(m);
    return m;
  };

  const render = () => {
    const counts = [0, 0, 0, 0], nodes = new Map();
    for (const t of told.threads) {
      const node = find(t.anchor.selector);
      nodes.set(t.number, node);
      const at = COUNTED.indexOf(groupOf(t, node));
      if (at >= 0) counts[at] += 1;
    }
    if (counts.join() !== counted) { counted = counts.join(); tell('counts', { counts }); }
    const width = document.documentElement.scrollWidth, kept = new Set(), drawn = [];
    for (const pin of pinsOf()) {
      if (pin.status === 'resolved') continue;
      const node = nodes.has(pin.number) ? nodes.get(pin.number) : find(pin.anchor.selector);
      const place = placeOf(pin.anchor, node);
      if (!place) continue;
      const group = groupOf(pin, node), status = latest() ? group : 'plain';
      const shown = pin.status === 'staged' ? !told.filter : !told.filter || told.filter === group;
      const hot = told.hovered === pin.number;
      if (place.region) {
        const reg = outline(`region${status === 'addressed' ? ' addressed' : ''}${hot ? ' hot' : ''}`, place.region);
        if (!shown) reg.style.opacity = '.3';
        drawn.push(reg);
      }
      if (status === 'outdated') {
        const { x, y, width: w, height: ht } = place.box;
        drawn.push(outline('ghost', new DOMRect(x - 5, y - 4, w + 10, ht + 8)));
      }
      const m = markerFor(pin.number);
      m.pin = pin;
      const x = clamp(place.pin.x, 14, width - 14);
      const said = squash(pin.note, 64) || 'Mentioned';
      const left = x + Math.min(280, 40 + said.length * 6.6) > width - 8;
      const cls = `pin ${status}${hot ? ' peek' : ''}${shown ? '' : ' dim'}${left ? ' left' : ''}`;
      const badge = status === 'addressed' ? '✓' : String(pin.number);
      if (m.className !== cls) m.className = cls;
      if (m.firstChild.textContent !== badge) m.firstChild.textContent = badge;
      if (m.lastChild.textContent !== said) m.lastChild.textContent = said;
      m.style.left = `${x}px`;
      m.style.top = `${Math.max(place.pin.y, 14)}px`;
      kept.add(pin.number);
    }
    for (const [num, m] of markers) {
      if (!kept.has(num)) {
        if (here === num) { here = null; tell('hover', { number: null }); }
        m.remove();
        markers.delete(num);
      }
    }
    if (drag?.region) drawn.push(outline('region draft', subRect(onDoc(drag.graphic.getBoundingClientRect()), drag.region)));
    regions.replaceChildren(...drawn);
    if (pointed && ring.classList.contains('on')) show(pointed, ring.classList.contains('lock'));
  };

  const later = () => { if (!queued) { queued = true; requestAnimationFrame(() => { queued = false; render(); }); } };

  addEventListener('pointermove', (e) => {
    if (!told.annotating || card) return guides(null);
    if (ours(e)) { guides(null); if (told.hovered === null) show(null); return; }
    if (drag) {
      const [x0, y0] = fraction(drag.graphic, drag.x, drag.y), [x1, y1] = fraction(drag.graphic, e.clientX, e.clientY);
      drag.region = [Math.min(x0, x1), Math.min(y0, y1), Math.max(x0, x1), Math.max(y0, y1)];
      guides(drag.graphic, e);
      return render();
    }
    const g = graphicOf(e.target);
    if (g && !e.altKey) { show(null); guides(g, e); } else { guides(null); show(meaningful(e.target, e.altKey)); }
  }, true);

  addEventListener('pointerleave', () => { if (!drag) { guides(null); if (!card) show(null); } }, true);

  for (const t of ['mousedown', 'mouseup', 'dblclick', 'auxclick', 'contextmenu', 'submit']) {
    addEventListener(t, (e) => {
      if (e.isTrusted && !ours(e) && told.annotating) { e.preventDefault(); e.stopImmediatePropagation(); }
    }, true);
  }
  const intercept = (e) => {
    if (!e.isTrusted || ours(e)) return false;
    if (!told.annotating) { if (e.type === 'pointerdown' && card) close(); return false; }
    e.preventDefault();
    e.stopImmediatePropagation();
    if (card) { if (e.type === 'pointerdown') close(); return false; }
    return true;
  };
  addEventListener('pointerdown', (e) => {
    if (!intercept(e)) return;
    const g = graphicOf(e.target);
    if (g && !e.altKey) drag = { graphic: g, x: e.clientX, y: e.clientY, region: null };
  }, true);
  addEventListener('pointerup', (e) => {
    if (!intercept(e) || !drag) return;
    const { graphic: g, region } = drag, moved = Math.hypot(e.clientX - drag.x, e.clientY - drag.y) > 6;
    guides(null);
    if (moved && region) {
      compose(g, { kind: 'region', region }, subRect(g.getBoundingClientRect(), region));
      drag = { graphic: g, region, x: 0, y: 0 };
      render();
    } else {
      drag = null;
      compose(g, { kind: 'point', at: fraction(g, e.clientX, e.clientY) }, new DOMRect(e.clientX - 6, e.clientY - 6, 12, 12));
    }
  }, true);
  addEventListener('click', (e) => {
    if (!intercept(e)) return;
    const g = graphicOf(e.target);
    const node = g ? (e.altKey ? g : null) : meaningful(e.target, e.altKey);
    if (node) compose(node, { kind: 'element' }, boxOf(node));
  }, true);

  addEventListener('keydown', (e) => {
    if (ours(e) || e.metaKey || e.ctrlKey) return;
    const typing = e.target instanceof Element && e.target.closest('input,textarea,select,[contenteditable]');
    if (e.key === 'Escape' && (card || told.annotating)) {
      e.preventDefault();
      card ? close() : tell('annotating', { on: false });
    } else if (/^c$/i.test(e.key) && !typing && !e.altKey && latest()) {
      e.preventDefault();
      tell('annotating', { on: !told.annotating });
    }
  }, true);

  const handlers = {
    theme: ({ css }) => { host.style.cssText = baseStyle + css; },
    open: ({ number }) => {
      const hit = locatePin(number);
      if (hit) { hit.place.node.scrollIntoView({ block: 'nearest' }); openPin(hit.pin, hit.place.node.getBoundingClientRect()); }
    },
    sync: (msg) => {
      const before = told;
      told = {
        annotating: Boolean(msg.annotating), version: msg.version, latest: msg.latest,
        threads: Array.isArray(msg.threads) ? msg.threads : [], drafts: Array.isArray(msg.drafts) ? msg.drafts : [],
        hovered: msg.hovered ?? null, filter: msg.filter ?? null,
      };
      document.documentElement.toggleAttribute('data-foxfire-annotating', told.annotating);
      if (!told.annotating && before.annotating) { guides(null); if (!card) show(null); }
      if (told.hovered !== before.hovered) {
        if (told.hovered === null) revealed = null;
        const hit = !card && locatePin(told.hovered);
        if (!hit) { if (!card && !told.annotating) show(null); }
        else {
          if (revealed !== hit.pin.number) {
            revealed = hit.pin.number;
            if (here !== hit.pin.number) hit.place.node.scrollIntoView({ block: 'nearest', behavior: 'smooth' });
          }
          if ((hit.pin.anchor.target || {}).kind !== 'region') show(hit.place.node, true);
        }
      }
      render();
    },
  };
  rouge.onmessage = (message) => {
    try { const msg = JSON.parse(message); handlers[msg?.foxfire]?.(msg); } catch {}
  };

  const mount = () => {
    root.append(style, layer, fixed);
    (document.head || document.documentElement).append(cursor);
    document.documentElement.append(host);
    new MutationObserver((recs) => { if (recs.some((r) => !host.contains(r.target) && r.target !== host)) later(); })
      .observe(document.documentElement, { attributes: true, characterData: true, childList: true, subtree: true });
    for (const ev of ['resize', 'load']) addEventListener(ev, later);
    document.addEventListener('scroll', later, true);
    addEventListener('pageshow', (e) => e.persisted && tell('ready'));
    tell('ready');
  };
  document.readyState === 'loading' ? document.addEventListener('DOMContentLoaded', mount) : mount();
})();
