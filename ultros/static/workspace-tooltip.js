// Delegated desktop previews for item links and price sparklines inside #tc-page.
// Lazy-loaded on the first mouse hover or keyboard focus.
const CACHE = new Map();
const MAX_CACHE = 120;
const TTL_MS = 45_000;
const i18n = () => globalThis.__ultrosI18n;
const loc = () => {
    const fn = i18n()?.locale;
    if (fn) return fn();
    const raw = ((typeof document !== 'undefined' && (document.documentElement?.dataset?.locale || document.documentElement?.lang)) || 'en').trim().toLowerCase().replace(/_/g, '-');
    if (raw === 'zh-hans' || raw.startsWith('zh-cn') || raw === 'zh') return 'cn';
    if (raw === 'zh-hant' || raw.startsWith('zh-tw') || raw.startsWith('zh-hk') || raw.startsWith('zh-mo')) return 'tc';
    const base = raw.split('-')[0];
    return ['en', 'ja', 'de', 'fr', 'cn', 'ko', 'tc'].includes(base) ? base : 'en';
};
const bcp = () => i18n()?.bcp47?.() || (loc() === 'cn' ? 'zh-Hans' : loc() === 'tc' ? 'zh-Hant' : loc());
const _nf = new Map();
const fmtNum = (n, opts) => {
    if (i18n()?.fmtNum) return i18n().fmtNum(n, opts);
    const tag = bcp(), k = opts ? tag + '|' + JSON.stringify(opts) : tag;
    let f = _nf.get(k);
    if (!f) { if (_nf.size > 16) _nf.clear(); _nf.set(k, f = new Intl.NumberFormat(tag, opts)); }
    return f.format(n);
};
const t = (key, fallback, vars) => (i18n()?.t && i18n().locale?.() !== 'en') ? i18n().t(key, vars, fallback) : fallback;

function parseItemLink(anchor) {
    if (!anchor || anchor.closest('#overview .tc-identity, #tc-item-tooltip')) return null;
    let url;
    try { url = new URL(anchor.href, location.origin); } catch { return null; }
    if (url.origin !== location.origin) return null;
    const m = url.pathname.match(/^\/item\/(?:([^/]+)\/)?(\d+)$/);
    if (!m) return null;
    const id = Number(m[2]);
    if (!Number.isInteger(id) || id <= 0) return null;
    const fallbackWorld = document.querySelector('.tc-world')?.dataset.home
        || document.querySelector('#overview')?.dataset.scope
        || document.querySelector('#tc-recents')?.dataset.market
        || 'North-America';
    const world = m[1] ? decodeURIComponent(m[1]) : fallbackWorld;
    // Skip hovering links to the exact item currently displayed in #overview.
    const currentItem = document.querySelector('#overview')?.dataset.item;
    if (currentItem && Number(currentItem) === id && !anchor.closest('#sources, #related, #tc-search-results')) {
        return null;
    }
    return { world, id };
}

function getCard(world, id, abort) {
    const lang = loc();
    const key = lang + ':' + world + ':' + id;
    const now = Date.now();
    const cached = CACHE.get(key);
    if (cached && now - cached.at < TTL_MS) return Promise.resolve(cached.data);
    const url = '/market-beta/item-card/' + encodeURIComponent(world) + '/' + id
        + (lang !== 'en' ? '?lang=' + encodeURIComponent(lang) : '');
    return fetch(url, {
        credentials: 'omit',
        signal: abort,
    }).then(r => {
        if (!r.ok) return null;
        return r.json().then(data => {
            if (CACHE.size >= MAX_CACHE) CACHE.delete(CACHE.keys().next().value);
            CACHE.set(key, { at: Date.now(), data });
            return data;
        });
    }).catch(() => null);
}

function mk(tag, cls, text) {
    const node = document.createElement(tag);
    if (cls) node.className = cls;
    if (text != null) node.textContent = text;
    return node;
}

function renderCard(card, data, world) {
    card.replaceChildren();
    const head = mk('div', 'tc-tip-head');
    const img = document.createElement('img');
    img.src = '/static/itemicon/' + data.id + '?size=Small';
    img.width = img.height = 40;
    img.alt = '';
    const meta = mk('div', 'tc-tip-meta');
    meta.append(mk('strong', 'tc-tip-name', data.name));
    const subParts = [data.category, 'iLvl ' + fmtNum(data.ilvl)];
    if (data.equip_level > 1) subParts.push('Lv ' + fmtNum(data.equip_level));
    if (data.craftable) subParts.push(t('craftable', 'Craftable'));
    meta.append(mk('small', 'tc-tip-sub', subParts.join(' · ')));
    head.append(img, meta);
    card.append(head);

    const prices = mk('dl', 'tc-tip-prices');
    const addPrice = (label, isHq, offer) => {
        const row = mk('div', 'tc-tip-row');
        const dt = mk('dt');
        const badge = mk('span', 'tc-grade', label);
        if (isHq) badge.dataset.hq = 'true';
        dt.append(badge);
        const dd = mk('dd', offer ? 'tc-gil tc-price' : 'tc-dim',
            offer ? fmtNum(offer.price) : '—');
        if (offer && offer.world && offer.world !== world) {
            dd.append(mk('small', 'tc-dim', ' · ' + offer.world));
        }
        row.append(dt, dd);
        prices.append(row);
    };
    addPrice(t('nq', 'NQ'), false, data.nq);
    if (data.can_be_hq) addPrice(t('hq', 'HQ'), true, data.hq);
    if (data.vendor) {
        const row = mk('div', 'tc-tip-row');
        row.append(mk('dt', '', t('vendor_available', 'Vendor')), mk('dd', 'tc-gil', fmtNum(data.vendor)));
        prices.append(row);
    }
    card.append(prices);
    if (data.description) {
        card.append(mk('p', 'tc-tip-desc', data.description));
    }
}

function placeCard(card, rect, width, height) {
    const pad = 12;
    let left = rect.left;
    if (left + width > innerWidth - pad) left = Math.max(pad, innerWidth - width - pad);
    if (left < pad) left = pad;
    let top = rect.bottom + 8;
    if (top + height > innerHeight - pad && rect.top - height - 8 > pad) {
        top = rect.top - height - 8;
    }
    card.style.left = Math.round(left) + 'px';
    card.style.top = Math.round(top) + 'px';
}

// Match each real price to its plotted vertex. The Trends path starts each
// run with M followed by h0 (an isolated hour), then L for each adjacent hour.
// A zero advances the clock without consuming a vertex.
function sparkSamples(svg) {
    const prices = svg.dataset.spark.split(',').map(Number);
    const points = svg.querySelector('polyline')?.points ??
        Array.from(svg.querySelector('path').getAttribute('d').matchAll(/[ML](\d+) (\d+)/g),
            ([, x, y]) => ({ x: Number(x), y: Number(y) }));
    const samples = [];
    for (const [i, price] of prices.entries()) {
        if (!price) continue;
        const point = points[samples.length];
        if (!point) return [];
        samples.push({ x: point.x, y: point.y, price, age: prices.length - 1 - i });
    }
    return samples;
}

function sparkHover(svg, shell) {
    const samples = sparkSamples(svg);
    // SVG view boxes can be padded and letterboxed in narrow columns.
    const matrix = svg.getScreenCTM();
    if (!samples.length || !matrix?.a) return;
    const rect = svg.getBoundingClientRect();
    const dot = mk('div', 'tc-spark-tip');
    dot.style.color = getComputedStyle(svg).color;
    dot.setAttribute('aria-hidden', 'true');
    const label = mk('span');
    if (rect.top < 48) label.style.top = (rect.bottom + 5) + 'px';
    else label.style.bottom = (innerHeight - rect.top + 5) + 'px';
    dot.append(label);
    // Keep both marker and label outside clipped and recycled table rows.
    shell.append(dot);
    let previous;
    const move = clientX => {
        const x = (clientX - matrix.e) / matrix.a;
        const sample = samples.reduce((a, b) => Math.abs(b.x - x) < Math.abs(a.x - x) ? b : a);
        if (previous === sample) return;
        previous = sample;
        const when = !sample.age ? t('sparkline_now', 'now') : (svg.dataset.daily
            ? t('sparkline_days_ago', '{n}d ago')
            : t('sparkline_hours_ago', '{n}h ago')).replace('{n}', fmtNum(sample.age));
        label.textContent = fmtNum(sample.price) + ' ' + t('gil', 'gil') + ' · ' + when;
        dot.style.setProperty('--spark-x', (matrix.e + matrix.a * sample.x) + 'px');
        dot.style.top = (matrix.f + matrix.d * sample.y) + 'px';
    };
    return { move, remove: () => dot.remove() };
}

export function enableTooltips(root, signal, initialAnchor, initialX) {
    let card = document.getElementById('tc-item-tooltip');
    if (!card) {
        card = mk('div');
        card.id = 'tc-item-tooltip';
        card.setAttribute('role', 'tooltip');
        card.hidden = true;
        (document.querySelector('.app-shell') || document.body).append(card);
    }
    let timer = 0;
    let positionFrame = 0;
    let activeAnchor = null;
    let focused = false;
    let description;
    let inflight = null;
    let spark;

    const hide = () => {
        clearTimeout(timer);
        timer = 0;
        if (positionFrame) {
            cancelAnimationFrame(positionFrame);
            positionFrame = 0;
        }
        inflight?.abort();
        inflight = null;
        spark?.remove();
        spark = null;
        if (activeAnchor && !card.hidden) {
            if (description == null) activeAnchor.removeAttribute('aria-describedby');
            else activeAnchor.setAttribute('aria-describedby', description);
        }
        focused = false;
        activeAnchor = null;
        card.hidden = true;
    };

    const showFor = (anchor, clientX) => {
        // A focused link previews the item even when it wraps a sparkline.
        const svg = clientX != null && (anchor.dataset.spark ? anchor : anchor.querySelector('svg[data-spark]'));
        if (svg) {
            hide();
            activeAnchor = anchor;
            spark = sparkHover(svg, card.parentElement);
            spark?.move(clientX);
            return;
        }
        const info = parseItemLink(anchor);
        if (!info) return;
        if (activeAnchor === anchor && !card.hidden) {
            focused = clientX == null;
            return;
        }
        hide();
        activeAnchor = anchor;
        focused = clientX == null;
        const open = async () => {
            if (signal.aborted || !anchor.isConnected || activeAnchor !== anchor) return;
            inflight = new AbortController();
            const request = inflight.signal;
            const data = await getCard(info.world, info.id, request);
            if (request.aborted || !data || activeAnchor !== anchor || !anchor.isConnected) return;
            // Read anchor geometry before mutating card DOM so we never force a sync reflow.
            const rect = anchor.getBoundingClientRect();
            const estWidth = Math.min(304, innerWidth - 24);
            const estHeight = 120 + (data.can_be_hq ? 24 : 0) + (data.vendor ? 24 : 0) + (data.description ? 56 : 0);
            renderCard(card, data, info.world);
            placeCard(card, rect, estWidth, estHeight);
            card.hidden = false;
            description = anchor.getAttribute('aria-describedby');
            anchor.setAttribute('aria-describedby', description ? description + ' ' + card.id : card.id);
            positionFrame = requestAnimationFrame(() => {
                positionFrame = 0;
                if (signal.aborted || activeAnchor !== anchor || card.hidden) return;
                const width = card.offsetWidth || estWidth;
                const height = card.offsetHeight || estHeight;
                // The browser can scroll a newly focused link before this frame.
                if (focused || width !== estWidth || height !== estHeight) {
                    placeCard(card, focused ? anchor.getBoundingClientRect() : rect, width, height);
                }
            });
        };
        if (focused) open();
        else timer = setTimeout(open, 280);
    };

    root.addEventListener('focusin', e => {
        const anchor = e.target.closest?.('a[href*="/item/"]:focus-visible');
        if (anchor) showFor(anchor);
    }, { signal });
    root.addEventListener('focusout', e => {
        if (focused && e.target === activeAnchor) hide();
    }, { signal });

    root.addEventListener('pointerover', e => {
        if (e.pointerType !== 'mouse') return;
        const anchor = e.target.closest?.('svg[data-spark], a[href*="/item/"]');
        if (anchor && anchor !== activeAnchor) showFor(anchor, e.clientX);
    }, { signal });

    root.addEventListener('pointermove', e => {
        if (spark && e.pointerType === 'mouse') spark.move(e.clientX);
    }, { signal });

    root.addEventListener('pointerout', e => {
        if (!activeAnchor || focused) return;
        if (activeAnchor.contains(e.relatedTarget)) return;
        hide();
    }, { signal });

    root.addEventListener('pointerdown', hide, { signal });
    window.addEventListener('scroll', () => {
        if (!focused || !activeAnchor?.isConnected) return hide();
        if (card.hidden || positionFrame) return;
        positionFrame = requestAnimationFrame(() => {
            positionFrame = 0;
            placeCard(card, activeAnchor.getBoundingClientRect(), card.offsetWidth, card.offsetHeight);
        });
    }, { signal, passive: true, capture: true });
    window.addEventListener('resize', hide, { signal });
    document.addEventListener('keydown', e => { if (e.key === 'Escape') hide(); }, { signal });
    signal.addEventListener('abort', hide, { once: true });

    if (initialAnchor) showFor(initialAnchor, initialX);
}
