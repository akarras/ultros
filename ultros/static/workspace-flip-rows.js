// Included only when a history column is on the board or Live prices is pressed.
const identity = row => {
    const {listItem, listQuality} = row.cells[0].dataset;
    return [Number(listItem), listQuality === 'hq'];
};

// A virtual row may be detached and reinserted. Observe mounted rows only,
// coalescing changes during a fast scroll or a local sort.
function visibleRows(table, signal, update) {
    const body = table.tBodies[0], visible = new Set();
    let timer;
    function changed() {
        if (signal.aborted) return;
        clearTimeout(timer);
        timer = setTimeout(() => update([...visible].filter(row => row.isConnected)), 150);
    }
    const observer = new IntersectionObserver(entries => {
        for (const {target, isIntersecting} of entries) {
            if (isIntersecting && target.parentNode === body) visible.add(target);
            else visible.delete(target);
        }
        changed();
    });
    const changes = new MutationObserver(records => {
        for (const record of records) {
            for (const row of record.removedNodes) if (row.cells) {
                observer.unobserve(row);
                visible.delete(row);
            }
            for (const row of record.addedNodes) if (row.cells) observer.observe(row);
        }
        changed();
    });
    for (const row of body.rows) observer.observe(row);
    changes.observe(body, {childList:true});
    signal.addEventListener('abort', () => {
        clearTimeout(timer);
        changes.disconnect();
        observer.disconnect();
    }, {once:true});
}

async function batch(query, body, signal) {
    const response = await fetch('/market-beta/flip-finder/visible?' + query, {
        method:'POST', headers:{'Content-Type':'application/json'}, body:JSON.stringify(body), signal,
    });
    if (!response.ok) throw new Error('Flip Finder update failed');
    return response.json();
}

function draw(td, line) {
    td.textContent = '—';
    if (!line) return;
    const a = document.createElement('a');
    a.href = line.url;
    a.className = line.class;
    a.setAttribute('aria-label', line.summary);
    if (td.dataset.field === 'market-drift-7' || !line.points) {
        a.title = line.summary;
        a.textContent = line.delta;
    } else {
        const svg = document.createElementNS('http://www.w3.org/2000/svg','svg');
        svg.setAttribute('viewBox','-2 -1 124 30');
        svg.setAttribute('aria-hidden','true');
        svg.classList.add('tc-spark');
        svg.dataset.spark = line.prices;
        if (td.dataset.field === 'market-floor-30') svg.dataset.daily = 'true';
        const plot = document.createElementNS(svg.namespaceURI,'polyline');
        plot.setAttribute('points',line.points);
        plot.setAttribute('fill','none');
        plot.setAttribute('stroke','currentColor');
        plot.setAttribute('stroke-width','1.8');
        plot.setAttribute('stroke-linejoin','round');
        plot.setAttribute('stroke-linecap','round');
        svg.append(plot);
        a.append(svg);
    }
    td.replaceChildren(a);
}

const CHARTS = ['market-trend-7','market-drift-7','market-floor-30'];
/** `query` returns the view with the columns it shows now. The result looks
 *  for charts again after those change. */
export function historyRows(table, query, signal) {
    if (signal.aborted || !window.IntersectionObserver) return;
    let cache = new Map(), pending = new Set(), held = [];
    const columns = () => [...table.tHead.rows[0].cells].filter(th => CHARTS.includes(th.dataset.widthKey));
    let current = [], retry;
    // Adopt server-rendered history, including empty observations.
    const blank = (row, heads) => heads.map(th => row.cells[th.cellIndex]).filter(td => !td.firstChild);
    async function refresh(rows) {
        if (signal.aborted) return;
        current = rows;
        const heads = columns(), keys = heads.map(th => th.dataset.widthKey);
        if (keys.some(key => !held.includes(key))) {
            // The server only sends the charts it was asked for.
            cache = new Map();
            pending = new Set();
            held = keys;
        }
        const missing = new Map();
        for (const row of rows) {
            const cells = blank(row, heads);
            if (!cells.length) continue;
            const pair = identity(row), key = pair.join();
            if (cache.has(key)) {
                const [trend, floor] = cache.get(key);
                for (const td of cells) draw(td, td.dataset.field === 'market-floor-30' ? floor : trend);
            } else if (!pending.has(key)) missing.set(key, pair);
        }
        if (!missing.size) return;
        const request = [...missing.values()].slice(0, 64), mine = pending;
        for (const pair of request) pending.add(pair.join());
        try {
            const records = await batch(query(), {charts:request}, signal);
            if (signal.aborted || mine !== pending) return;
            if (records.length !== request.length) throw Error('Incomplete history');
            for (const [id, hq, trend, floor] of records) {
                if (cache.size >= 400) cache.delete(cache.keys().next().value);
                cache.set([id, hq].join(), [trend, floor]);
            }
        } catch {
            if (!signal.aborted && mine === pending) {
                clearTimeout(retry);
                retry = setTimeout(() => refresh(current), 10000);
            }
            return;
        } finally {
            for (const pair of request) mine.delete(pair.join());
        }
        refresh(current);
    }
    signal.addEventListener('abort', () => clearTimeout(retry), {once:true});
    visibleRows(table, signal, refresh);
    return () => refresh(current);
}

// Match flip_profit's integer sale tax, including break-even trades.
export function noMargin(price, floor, tax) {
    return price == null || floor != null && price >= (tax ? Math.floor(floor * 95 / 100) : floor);
}

const watches = new WeakMap();
export async function live(toggle, table, lifetime) {
    if (watches.has(toggle)) {
        watches.get(toggle).abort();
        return;
    }
    const {watchMarkets} = await import('./workspace-live.js' + new URL(import.meta.url).search);
    if (lifetime.aborted) return;
    if (watches.has(toggle)) return;
    const controller = new AbortController(), {signal} = controller;
    watches.set(toggle, controller);
    lifetime.addEventListener('abort', () => controller.abort(), {signal});
    const hint = document.getElementById('tc-flip-status'), status = hint.firstElementChild;
    status.textContent = toggle.textContent;
    const query = new URLSearchParams({world:toggle.dataset.world});
    const format = new Intl.NumberFormat(document.documentElement.lang || 'en');
    const amount = n => n == null ? '—' : format.format(n);
    toggle.setAttribute('aria-pressed','true');
    hint.hidden = false;
    let watch, previous;
    const rendered = new Set();
    const clear = () => {
        watch?.abort();
        // Include detached rows retained by the board for later scrolling.
        for (const line of rendered) line.remove();
        rendered.clear();
    };
    signal.addEventListener('abort', () => {
        clear();
        watches.delete(toggle);
        toggle.setAttribute('aria-pressed','false');
        hint.hidden = true;
    }, {once:true});
    visibleRows(table, signal, rows => {
        const offers = new Map();
        for (const row of rows.slice(0,64)) {
            const link = row.querySelector('.tc-result-actions a');
            const source = link && new URL(link.href).searchParams.get('compare-buy-from');
            if (!source) continue;
            const route = [...identity(row), source];
            offers.set(route.join(), {row, route});
        }
        if (previous?.size === offers.size && [...offers].every(([key, {row}]) => previous.get(key)?.row === row)) return;
        previous = offers;
        clear();
        if (!offers.size) { status.textContent = toggle.textContent; return; }
        watch = new AbortController();
        const quotes = [...offers.values()].map(o => o.route);
        const Items = [...new Set(quotes.map(([item]) => item))];
        watchMarkets({
            signal:watch.signal, status, initial:true,
            subscriptions:[{AddSubscribe:{filter:{Items}, msg_type:'Listings', subscription_id:1}}],
            relevant:() => true,
            async update(signal) {
                const records = await batch(query, {quotes}, signal);
                if (signal.aborted) return;
                for (const [id, hq, source, price, quantity, floor] of records) {
                    const row = offers.get([id,hq,source].join())?.row;
                    if (!row?.isConnected) continue;
                    const cell = row.cells[row.cells.length - 1];
                    let line = cell.querySelector('.tc-live-quote');
                    if (!line) {
                        line = document.createElement('small');
                        line.className = 'tc-live-quote';
                        rendered.add(line);
                        cell.querySelector('.tc-result-actions').prepend(line);
                    }
                    const buy = price == null ? '—' : amount(price) + ' × ' + amount(quantity);
                    line.textContent = buy + ' → ' + amount(floor);
                    line.title = source + ' → ' + toggle.dataset.world + ' · ' + line.textContent;
                    line.classList.toggle('tc-loss', noMargin(price, floor, toggle.dataset.tax !== '0'));
                }
            },
        });
    });
}
