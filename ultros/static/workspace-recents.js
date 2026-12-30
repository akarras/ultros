// Extra prices for the eight home cards or the current page of history.
// A failed offer or sales read must leave every other part usable.
const svgNS = 'http://www.w3.org/2000/svg';
const threshold = Math.fround(0.05);

// Match Classic's f32 arithmetic before rounding to one decimal. At exactly
// ±0.05 the signed number is visible but the pill is still neutral.
function changePercent(first, last) {
    if (!(first > 0)) return 0;
    const f = Math.fround;
    const difference = f(f(last) - f(first));
    return f(f(difference / f(first)) * 100);
}

// Classic's 80×24 sparkline interpolates missing hours and holds the first
// and last price out to the edges. A straight segment interpolates internal
// gaps. Keep only observed vertices in the polyline for workspace-tooltip.
function sparkline(points, change) {
    const prices = points.filter(Boolean);
    const low = Math.min(...prices);
    const span = Math.max(1, Math.max(...prices) - low);
    const x = i => (80 * i / (points.length - 1)).toFixed(1);
    const y = price => (22 - 20 * (price - low) / span).toFixed(1);
    const svg = document.createElementNS(svgNS, 'svg');
    svg.setAttribute('viewBox', '0 0 80 24');
    svg.setAttribute('aria-hidden', 'true');
    svg.setAttribute('class', change > 0 ? 'tc-gain' : change < 0 ? 'tc-loss' : 'tc-dim');
    svg.setAttribute('fill', 'none');
    svg.setAttribute('stroke', 'currentColor');
    svg.setAttribute('stroke-width', '1.5');
    svg.setAttribute('stroke-linecap', 'round');
    svg.setAttribute('stroke-linejoin', 'round');
    svg.dataset.spark = points.join(',');
    const line = document.createElementNS(svgNS, 'polyline');
    const vertices = [];
    points.forEach((price, i) => {
        if (price) vertices.push(x(i) + ',' + y(price));
    });
    line.setAttribute('points', vertices.join(' '));
    svg.append(line);
    if (!points[0] || !points.at(-1)) {
        const edges = document.createElementNS(svgNS, 'path');
        edges.setAttribute('d', 'M' + vertices[0] + 'H0 M' + vertices.at(-1) + 'H80');
        svg.append(edges);
    }
    return svg;
}

// Same address as the hover card, so the browser keeps one copy for both.
async function offers({market, lang}, {id, label}, number, signal) {
    try {
        const response = await fetch('/market-beta/item-card/' + encodeURIComponent(market) + '/' + id
            + (lang !== 'en' ? '?lang=' + encodeURIComponent(lang) : ''),
            {credentials:'omit', referrerPolicy:'no-referrer', signal});
        if (!response.ok) return;
        const card = await response.json();
        const hq = globalThis.__ultrosI18n?.t?.('hq', null, 'HQ') || 'HQ';
        const prices = [card.nq && number.format(card.nq.price), card.hq && hq + ' ' + number.format(card.hq.price)].filter(Boolean);
        if (!prices.length || signal.aborted) return;
        const offer = document.createElement('small');
        offer.className = 'tc-gil';
        offer.textContent = prices.join(' · ');
        label.after(offer);
    } catch { /* Sales and names are independent of current offers. */ }
}

export async function recentPrices(root, cards, signal) {
    if (!cards.length || signal.aborted) return;
    const {market, lang, saleLabel} = root.dataset;
    const locale = lang === 'cn' ? 'zh-Hans' : lang === 'tc' ? 'zh-Hant' : lang;
    const number = new Intl.NumberFormat(locale);
    if (market) for (const card of cards) offers(root.dataset, card, number, signal);
    // The hourly endpoint only accepts individual worlds. For a DC or
    // region, retain the selected offers and show Classic's home-world
    // sales separately. The toolbar contains the server-validated cookie.
    const world = root.dataset.world || (market && document.querySelector('.tc-world')?.dataset.home);
    if (!world) return;
    const ids = [...new Set(cards.map(card => card.id))].sort((a,b) => a-b);
    let data;
    try {
        const response = await fetch('/api/v1/sparklines/' + encodeURIComponent(world), {
            method:'POST', headers:{'Content-Type':'application/json'}, signal,
            credentials:'omit', referrerPolicy:'no-referrer', cache:'no-store', redirect:'error',
            body:JSON.stringify({items:ids.map(id => [id, false]), hours:24}),
        });
        if (!response.ok) return;
        data = await response.json();
    } catch { return; }
    if (signal.aborted || !Array.isArray(data?.series)) return;
    const byItem = new Map();
    for (const s of data.series) {
        if (s?.hq === false && s.world_id === data.world_id) byItem.set(s.item_id, s);
    }
    const percent = new Intl.NumberFormat(locale, {
        style:'percent', signDisplay:'always', minimumFractionDigits:1, maximumFractionDigits:1,
        roundingMode:'halfEven',
    });
    const language = new URL(location.href).searchParams.has('lang') ? '&lang=' + encodeURIComponent(lang) : '';
    for (const [index, {id, row, label}] of cards.entries()) {
        const {first_price:first, last_price:last, points} = byItem.get(id) || {};
        if (!Number.isInteger(last) || last <= 0 || !Array.isArray(points) || points.length !== 24 ||
            !points.every(n => Number.isInteger(n) && n >= 0) || !points.some(Boolean)) continue;
        const change = changePercent(first, last);
        const sale = document.createElement('a');
        sale.className = 'tc-recent-sale';
        sale.href = '/item/' + encodeURIComponent(world) + '/' + id + '?quality=nq' + language + '#market-history';
        sale.dataset.topcoatLink = 'intent';
        // A separate chart link keeps the item's hover preview available.
        // Refer to the name by ID because its public block may arrive later.
        label.id = 'tc-recent-name-' + index;
        sale.id = 'tc-recent-sale-' + index;
        sale.setAttribute('aria-labelledby', label.id + ' ' + sale.id);
        const title = document.createElement('span');
        title.textContent = market && market !== world ? world + ' · ' + saleLabel : saleLabel;
        const price = document.createElement('span');
        price.className = 'tc-gil';
        price.textContent = number.format(last);
        const delta = document.createElement('span');
        delta.className = change > threshold ? 'tc-gain' : change < -threshold ? 'tc-loss' : 'tc-dim';
        delta.textContent = Math.abs(change) < threshold ? '—' : percent.format(change / 100);
        sale.append(title, price, delta, sparkline(points, change));
        row.append(sale);
    }
}

export function renderHome(recents, {el, link, read, signal}) {
    const key = 'recently_viewed';
    let request;
    function refresh() {
        request?.abort();
        const recent = read(key);
        const ids = Array.isArray(recent)
            ? recent.filter(id => Number.isInteger(id) && id > 0 && id <= 2147483647).slice(0, 8) : [];
        if (!ids.length) {
            recents.replaceChildren();
            recents.className = '';
            return;
        }
        request = new AbortController();
        const current = request.signal;
        const clear = el('button', recents.dataset.clear, 'tc-secondary tc-button');
        clear.type = 'button';
        clear.setAttribute('aria-live', 'polite');
        let timer;
        const reset = () => {
            clearTimeout(timer);
            timer = undefined;
            clear.textContent = recents.dataset.clear;
        };
        current.addEventListener('abort', () => clearTimeout(timer), {once:true});
        clear.addEventListener('click', () => {
            if (!timer) {
                clear.textContent = recents.dataset.confirmClear;
                timer = setTimeout(reset, 3000);
                return;
            }
            reset();
            // Another tab can change history before its storage event arrives.
            if (JSON.stringify(read(key)) !== JSON.stringify(recent)) return refresh();
            try { localStorage.setItem(key, '[]'); }
            catch { clear.textContent = recents.dataset.error; return; }
            refresh();
        }, {signal:current});
        homeCards(recents, ids, clear, el, link, current);
    }
    signal.addEventListener('abort', () => request?.abort(), {once:true});
    window.addEventListener('storage', e => { if (!e.key || e.key === key) refresh(); }, {signal});
    window.addEventListener('pageshow', e => { if (e.persisted) refresh(); }, {signal});
    refresh();
}

function homeCards(recents, ids, clear, el, link, signal) {
    const market = recents.dataset.market || '';
    const version = recents.dataset.version || '';
    const lang = recents.dataset.lang || 'en';
    const language = new URL(location.href).searchParams.has('lang') ? '?lang=' + encodeURIComponent(lang) : '';
    const blockWidth = Number(recents.dataset.block) || 0;
    recents.className = 'tc-recents';
    const header = el('div', '', 'tc-title');
    header.append(el('h2', recents.dataset.heading), link('/history' + language, recents.dataset.allHistory + ' →'), clear);
    const list = el('div', '', 'tc-recents-grid');
    const blocks = new Map();
    const cards = [];
    for (const id of ids) {
        const href = market ? '/item/' + encodeURIComponent(market) + '/' + id : '/item/' + id;
        const a = link(href + language, '');
        a.className = 'tc-recent-card';
        a.dataset.topcoatLink = 'intent';
        const img = document.createElement('img');
        img.src = '/static/itemicon/' + id + '?size=Small';
        img.width = img.height = 28;
        img.alt = '';
        const label = el('span', recents.dataset.itemLabel + ' ' + id);
        const text = el('span', '', 'tc-recent-text');
        text.append(label);
        a.append(img, text);
        const row = el('div', '', 'tc-recent-entry');
        row.append(a);
        list.append(row);
        cards.push({id, row, label});
        if (version && blockWidth > 0) {
            const block = Math.floor(id / blockWidth);
            if (!blocks.has(block)) blocks.set(block, []);
            blocks.get(block).push([id, label]);
        }
    }
    recents.replaceChildren(header, list);
    for (const [block, entries] of blocks) {
        fetch('/static/item-names/' + encodeURIComponent(version) + '/' + encodeURIComponent(lang) + '/' + block, {
            credentials: 'omit',
            referrerPolicy: 'no-referrer',
            signal,
        }).then(r => r.ok ? r.json() : null).then(data => {
            if (!data || signal?.aborted) return;
            for (const [id, label] of entries) {
                const name = data[id % blockWidth];
                if (typeof name === 'string' && name) label.textContent = name;
            }
        }).catch(() => {});
    }
    if (market) recentPrices(recents, cards, signal).catch(() => {});
}
