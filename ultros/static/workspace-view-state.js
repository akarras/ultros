// Loaded for applied filters and local restores. The dialog and its template
// stay lazy even on a direct visit to a filtered grid.
const LOCAL = 'local-storage', LIMIT = 16384;
const cookieName = (tool,last) => (last ? 'ultros_tc_last_' : 'ultros_tc_view_') + tool;
const storageKey = (tool,last) => 'ultros.topcoat.' + (last ? 'last.' : 'default.') + tool;
const cookie = (name, header = document.cookie) => header.split(';').map(s => s.trim())
    .find(s => s.startsWith(name + '='))?.slice(name.length + 1);

// Active tabs contain the server's applied filters (including a Classic
// buy world translated into source). Forms can contain unsent edits.
export function current({tool,parent,world}) {
    const active = parent.id === 'tc-analysis' && parent.querySelector(tool === 'flip-finder'
        ? '.tc-flip-modes a[aria-current=true]' : '.tc-section-tabs a[aria-current=true]');
    const params = new URLSearchParams(active?.search ?? location.search);
    if (params.has('field')) {
        // On the catalog grids a native GET still has the editor inputs in
        // the URL. The next rule form carries the server's normalized rule.
        const applied = parent.querySelector('#tc-filters input[name=gf], #tc-exchange-calculate input[name=gf]')?.defaultValue;
        if (applied) params.set('gf',applied);
        for (const key of ['field','op','bound','upper']) params.delete(key);
    }
    for (const key of ['page','full','lang']) params.delete(key);
    if (tool === 'items') {
        params.delete('market');
        params.delete('items-page');
    }
    if (tool === 'scrip-sources' || tool === 'venture-analyzer') params.delete('item');
    if (world) params.set('world', world);
    return params;
}

function portable(tool, query) {
    const params = new URLSearchParams(query);
    for (const key of ['lang','world','full','page']) params.delete(key);
    if (tool === 'scrip-sources' || tool === 'venture-analyzer') params.delete('item');
    if (tool === 'items') {
        for (const key of ['category','market','items-page','show-non-market']) params.delete(key);
    }
    if (tool === 'currency-exchange') params.delete('currency_amount');
    params.set('page','1');
    return params.toString();
}

function token(tool, value, secure, last) {
    if (!/^[a-z]+(?:-[a-z]+)*$/.test(tool)) return null;
    const text = cookieName(tool,last) + '=' + value + '; Path=/' + tool + '; SameSite=Lax; Max-Age=' +
        (value ? '31536000' : '0') + (secure ? '; Secure' : '');
    return text.length <= 3500 ? text : null;
}

function preference(tool, query, secure, last) {
    const value = query === null ? '' : portable(tool,query);
    if (value.length > LIMIT) return;
    const encoded = encodeURIComponent(value);
    return {value, encoded, text:token(tool,encoded,secure,last)};
}

export const viewCookie = (tool,query,secure) => preference(tool,query,secure,false)?.text ?? null;
export const hasDefault = tool => !!cookie(cookieName(tool,false));

// Small preferences work with cookies alone. A marker is published only
// after the complete, bounded query is stored on this device.
export function write(tool, query, invalidate, last = false) {
    const secure = location.protocol === 'https:';
    const name = cookieName(tool,last), key = storageKey(tool,last);
    const saved = preference(tool,query,secure,last);
    if (!saved) return false;
    const before = cookie(name);
    const local = !saved.text;
    const text = saved.text ?? token(tool,LOCAL,secure,last);
    if (!text) return false;
    if (local) localStorage.setItem(key,saved.value);
    const expected = local ? LOCAL : saved.encoded || undefined;
    if (before !== expected) {
        document.cookie = text;
        if (cookie(name) !== expected) throw new Error('View cookie unavailable');
    }
    if (!local && (before === LOCAL || query === null)) {
        try { localStorage.removeItem(key); } catch { /* The cookie is authoritative. */ }
    }
    if (local || before !== expected) invalidate();
    return true;
}

function localQuery(tool, [chosen,classic,recent,legacy]) {
    // Match analysis/defaults.rs. Never migrate or update a Classic record.
    const native = last => {
        const raw = localStorage.getItem(storageKey(tool,last));
        // Only a query we could have written can be replayed. In particular
        // this requires page=1 even if the query also contains a Classic v=1.
        if (raw && raw.length <= LIMIT && portable(tool,raw) === raw) return raw;
    };
    // If the server returned a bare grid, it already rejected any inline
    // cookies before the first marker. A missing marker payload still wins
    // over a lower priority view, as it does during SSR.
    if (chosen === LOCAL) return native(false);
    const key = tool === 'flip-finder' ? 'ultros.flipfinder' : 'ultros.grid.' + tool + '-grid';
    let raw;
    if (classic === LOCAL) raw = localStorage.getItem(key + '.default_view');
    else if (recent === LOCAL) return native(true);
    else {
        // Classic expires its last-view cookie when that query is oversized.
        // Don't retry the local copy of a rejected Classic cookie.
        if (!classic) raw = localStorage.getItem(key + '.default_view');
        if (!legacy) raw ??= localStorage.getItem('ultros.last-view.' + tool);
    }
    // Classic saved a deliberately unfiltered Flip Finder default as "".
    if (raw == null || raw.length > LIMIT) return;
    const params = new URLSearchParams(raw);
    if (params.has('full')) return;
    params.delete('lang');
    if (tool !== 'flip-finder') params.delete('world');
    params.set('v','1');
    return params.toString();
}

function readLocal(tool) {
    try {
        const header = document.cookie;
        const values = [cookieName(tool,false), 'ultros_default_' + tool,
            cookieName(tool,true), 'ultros_last_' + tool].map(name => cookie(name,header));
        return {raw:localQuery(tool,values), cookies:values.join(';')};
    } catch { /* Storage blocked. */ }
}

export async function track(parent, signal, {invalidatePrefetches}) {
    if (signal.aborted || !parent.isConnected) return;
    const initial = location.href, url = new URL(initial);
    const tool = url.pathname.split('/')[1];
    const pathWorld = parent.id === 'tc-analysis' && url.pathname.split('/')[2];
    const params = url.searchParams;
    if (params.has('full')) return;
    if ([...params.keys()].some(key => key !== 'lang' && (key !== 'world' || tool === 'flip-finder' && pathWorld))) {
        if (parent.querySelector('#tc-market-choice, #tc-column-filters [role=alert], .tc-note[role=alert]')) return;
        // page=1 is also how an intentional reset supersedes an older view.
        const applied = current({tool,parent});
        const reset = url.pathname.startsWith('/items/jobset/') ? params.get('items-page') === '1' : params.has('page');
        if (reset || params.has('v') || portable(tool,applied) !== 'page=1') {
            try {
                if (write(tool, applied, invalidatePrefetches, true)) return;
            } catch { /* An oversized view may not fit in local storage. */ }
            // Never reopen the previous query when a new one cannot be stored.
            try { write(tool, null, invalidatePrefetches, true); } catch { /* Cookies blocked. */ }
        }
        return;
    }
    if (tool === 'flip-finder' && params.has('world')) return;
    const {raw,cookies} = readLocal(tool) ?? {};
    if (!raw || raw.length > LIMIT) return;
    const saved = new URLSearchParams(raw);
    for (const [key,value] of params) if (key !== 'world' || !pathWorld) saved.set(key,value);
    url.search = saved.toString();
    // A stale local filter might now fall back to Classic. Check the renderer
    // without hydrating Classic or letting it record a Topcoat preference.
    const response = await fetch(url, {method:'HEAD',redirect:'error',cache:'no-store',signal});
    if (!response.ok || response.headers.get('x-ultros-renderer') !== 'server' ||
        signal.aborted || !parent.isConnected || location.href !== initial ||
        parent.querySelector('form[data-dirty]')) return;
    const latest = readLocal(tool);
    if (latest?.raw === raw && latest.cookies === cookies) location.replace(url.href);
}
