// Delegated desktop hover preview card for /item/ links inside #tc-page.
// Lazy-loaded only after first hover on fine-pointer devices; zero mobile cost.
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

export function enableTooltips(root, signal, initialAnchor) {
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
    let inflight = null;

    const hide = () => {
        clearTimeout(timer);
        timer = 0;
        if (positionFrame) {
            cancelAnimationFrame(positionFrame);
            positionFrame = 0;
        }
        inflight?.abort();
        inflight = null;
        activeAnchor = null;
        card.hidden = true;
    };

    const showFor = anchor => {
        const info = parseItemLink(anchor);
        if (!info) return;
        if (activeAnchor === anchor && !card.hidden) return;
        hide();
        activeAnchor = anchor;
        timer = setTimeout(async () => {
            if (signal.aborted || !anchor.isConnected || activeAnchor !== anchor) return;
            inflight = new AbortController();
            const data = await getCard(info.world, info.id, inflight.signal);
            if (signal.aborted || !data || activeAnchor !== anchor || !anchor.isConnected) return;
            // Read anchor geometry before mutating card DOM so we never force a sync reflow.
            const rect = anchor.getBoundingClientRect();
            const estWidth = Math.min(304, innerWidth - 24);
            const estHeight = 120 + (data.can_be_hq ? 24 : 0) + (data.vendor ? 24 : 0) + (data.description ? 56 : 0);
            renderCard(card, data, info.world);
            placeCard(card, rect, estWidth, estHeight);
            card.hidden = false;
            positionFrame = requestAnimationFrame(() => {
                positionFrame = 0;
                if (signal.aborted || activeAnchor !== anchor || card.hidden) return;
                const width = card.offsetWidth || estWidth;
                const height = card.offsetHeight || estHeight;
                if (width !== estWidth || height !== estHeight) {
                    placeCard(card, rect, width, height);
                }
            });
        }, 280);
    };

    root.addEventListener('pointerover', e => {
        if (e.pointerType !== 'mouse') return;
        const anchor = e.target.closest?.('a[href*="/item/"]');
        if (anchor && anchor !== activeAnchor) showFor(anchor);
    }, { signal });

    root.addEventListener('pointerout', e => {
        if (!activeAnchor) return;
        if (activeAnchor.contains(e.relatedTarget)) return;
        hide();
    }, { signal });

    root.addEventListener('pointerdown', hide, { signal });
    window.addEventListener('scroll', hide, { signal, passive: true, capture: true });
    document.addEventListener('keydown', e => { if (e.key === 'Escape') hide(); }, { signal });
    signal.addEventListener('abort', hide, { once: true });

    if (initialAnchor) showFor(initialAnchor);
}
