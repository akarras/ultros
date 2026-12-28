// Fast, race-free combobox search for Topcoat.
// Loads a compact, immutable, pack-versioned catalog lazily on focus/input so
// keystrokes filter synchronously in ~1 ms without hiding the list or racing
// in-flight requests. Falls back to the Topcoat suggestions shard while cold
// loading, on fetch errors, or for fuzzy typo queries with zero local hits.

const DIACRITICS = /[\u0300-\u036f]/g;
const NON_ALNUM = /[^a-z0-9]+/g;
const APOSTROPHES = /['’]/g;
const NON_ASCII = /[^\x00-\x7f]/;
const MAX_HITS = 8;
const MAX_TOOLS = 3;
const FALLBACK_DELAY_MS = 140;

const KIND_NAMES = [
    'category',
    'job equipment',
    'currency',
    'npc',
    'scrip source',
    'tool',
    'guide',
];

const KIND_WORDS = Object.assign(Object.create(null), {
    recipe: 'recipe',
    craft: 'recipe',
    crafting: 'recipe',
    venture: 'venture',
    retainer: 'venture',
    scrip: 'scrip source',
    collectable: 'scrip source',
    turnin: 'scrip source',
    npc: 'npc',
    vendor: 'npc',
    shop: 'npc',
    merchant: 'npc',
    currency: 'currency',
    exchange: 'currency',
    job: 'job equipment',
    gear: 'job equipment',
    equipment: 'job equipment',
    category: 'category',
    item: 'item',
});

const NO_INTENT_URLS = new Set(['/list', '/retainers', '/alerts', '/settings']);
const INTENT_TYPES = new Set(['item', 'category', 'currency', 'npc', 'job equipment', 'tool', 'guide']);

// Module-scoped index cache survives Topcoat soft navigations within a tab.
let cachedUrl = '';
let cachedIndex = null;
let cachedPromise = null;
let cachedFailed = false;

export function resetIndexCache() {
    cachedUrl = '';
    cachedIndex = null;
    cachedPromise = null;
    cachedFailed = false;
}

export function localResult(url) {
    return typeof url === 'string' &&
        url.startsWith('/') &&
        !url.startsWith('//') &&
        !/[\\\n\r\t]/.test(url);
}

export function normalizeText(text) {
    let s = String(text || '').toLowerCase();
    if (NON_ASCII.test(s)) s = s.normalize('NFD').replace(DIACRITICS, '');
    return s.replace(APOSTROPHES, '').replace(NON_ALNUM, ' ').trim();
}

function singular(word) {
    return word.endsWith('s') ? word.slice(0, -1) : word;
}

function singularContent(word) {
    if (word.length >= 5 && word.endsWith('ies')) return word.slice(0, -3) + 'y';
    if (word.length >= 5 && (word.endsWith('ches') || word.endsWith('shes') || word.endsWith('xes') || word.endsWith('zes'))) {
        return word.slice(0, -2);
    }
    if (word.length >= 4 && word.endsWith('s') && !word.endsWith('ss')) return word.slice(0, -1);
    return word;
}

export function prepareIndex(raw) {
    if (!raw || raw.v !== 2 || !Array.isArray(raw.cats) || !Array.isArray(raw.names) ||
        !Array.isArray(raw.ids) || !Array.isArray(raw.mc) || !Array.isArray(raw.other) ||
        raw.names.length !== raw.ids.length || raw.names.length !== raw.mc.length) {
        return null;
    }
    const cats = raw.cats;
    const catNorms = cats.map(normalizeText);
    const count = raw.names.length;
    const items = new Array(count);
    for (let i = 0; i < count; i++) {
        const name = raw.names[i];
        const marketCat = raw.mc[i];
        items[i] = {
            id: raw.ids[i],
            name,
            norm: normalizeText(name),
            marketCat,
            marketCatNorm: marketCat > 0 ? catNorms[marketCat] || '' : '',
            recipeId: 0,
            recipeCat: -1,
            ventureCat: -1,
            scripCat: -1,
        };
    }
    if (Array.isArray(raw.r)) {
        for (let i = 0; i + 2 < raw.r.length; i += 3) {
            const item = items[raw.r[i]];
            if (item) {
                item.recipeId = raw.r[i + 1];
                item.recipeCat = raw.r[i + 2];
            }
        }
    }
    if (Array.isArray(raw.vn)) {
        for (let i = 0; i + 1 < raw.vn.length; i += 2) {
            const item = items[raw.vn[i]];
            if (item) item.ventureCat = raw.vn[i + 1];
        }
    }
    if (Array.isArray(raw.sc)) {
        for (let i = 0; i + 1 < raw.sc.length; i += 2) {
            const item = items[raw.sc[i]];
            if (item) item.scripCat = raw.sc[i + 1];
        }
    }
    const other = new Array(raw.other.length);
    for (let i = 0; i < raw.other.length; i++) {
        const row = raw.other[i];
        const kind = row[0];
        const title = row[1];
        const url = row[2];
        const iconId = row.length > 3 ? row[3] : 0;
        const catIdx = row.length > 4 ? row[4] : -1;
        const keywords = row.length > 5 ? row[5] : '';
        const type = KIND_NAMES[kind] || 'item';
        const extra = kind === 3 && catIdx > 0
            ? catNorms[catIdx] || ''
            : kind === 5 && keywords
                ? normalizeText(keywords)
                : '';
        other[i] = {
            kind,
            type,
            title,
            url,
            iconId,
            category: catIdx >= 0 ? cats[catIdx] || '' : '',
            norm: normalizeText(title),
            extra,
        };
    }
    return { cats, items, other };
}

function tokenPosScore(haystack, token) {
    let pos = haystack.indexOf(token);
    if (pos === -1) return 0;
    const padded = ' ' + haystack + ' ';
    const exact = padded.indexOf(' ' + token + ' ');
    if (exact !== -1) return exact === 0 ? 100 : 80;
    let atStart = pos === 0 || haystack.charCodeAt(pos - 1) === 32;
    if (!atStart) {
        const boundary = haystack.indexOf(' ' + token, pos);
        if (boundary !== -1) {
            pos = boundary + 1;
            atStart = true;
        }
    }
    if (atStart) return pos === 0 ? 65 : 50;
    return 16;
}

function scoreMatch(norm, extra, fullQuery, contentQuery, allTokens, contentTokens, longestFirst) {
    // Fast rejection on the longest content token avoids scanning remaining tokens.
    const t0 = longestFirst[0];
    if (norm.indexOf(t0) === -1 && (!extra || extra.indexOf(t0) === -1)) return null;

    let titleHits = 0;
    for (let i = 0; i < contentTokens.length; i++) {
        const tok = contentTokens[i];
        if (norm.indexOf(tok) !== -1) {
            titleHits++;
        } else if (!extra || extra.indexOf(tok) === -1) {
            return null;
        }
    }

    let score = 0;
    if (norm === fullQuery) score += 1000;
    else if (contentQuery !== fullQuery && norm === contentQuery) score += 900;
    else if (norm.startsWith(fullQuery)) score += 320;
    else if (contentQuery !== fullQuery && norm.startsWith(contentQuery)) score += 280;
    else {
        const phrasePos = norm.indexOf(contentQuery);
        if (phrasePos !== -1) {
            score += (phrasePos === 0 || norm.charCodeAt(phrasePos - 1) === 32) ? 180 : 120;
        }
    }

    for (let i = 0; i < allTokens.length; i++) {
        const tok = allTokens[i];
        const ts = tokenPosScore(norm, tok);
        if (ts > 0) score += ts;
        else if (extra && extra.indexOf(tok) !== -1) score += 10;
    }

    score -= Math.min(norm.length, 80) * 0.25;
    return { score: Math.max(score, 1), matchedTitle: titleHits === contentTokens.length };
}

function insertTop(top, candidate, limit) {
    const score = candidate.score;
    if (top.length === limit && score <= top[limit - 1].score) return;
    let pos = top.length;
    while (pos > 0 && score > top[pos - 1].score) pos--;
    if (pos < limit) {
        top.splice(pos, 0, candidate);
        if (top.length > limit) top.pop();
    }
}

function runSearch(index, rawQuery, stripPlurals) {
    const fullQuery = normalizeText(rawQuery);
    if (!fullQuery) return [];
    const rawTokens = fullQuery.split(' ');
    const allTokens = stripPlurals ? rawTokens.map(singularContent) : rawTokens;
    const effectiveQuery = stripPlurals ? allTokens.join(' ') : fullQuery;

    const nudged = new Set();
    const nonNudge = [];
    for (let i = 0; i < allTokens.length; i++) {
        const kind = KIND_WORDS[singular(allTokens[i])];
        if (kind) nudged.add(kind);
        else nonNudge.push(allTokens[i]);
    }
    const contentTokens = nonNudge.length > 0 ? nonNudge : allTokens;
    const contentQuery = nonNudge.length > 0 ? nonNudge.join(' ') : effectiveQuery;
    const longestFirst = contentTokens.length > 1
        ? [...contentTokens].sort((a, b) => b.length - a.length)
        : contentTokens;

    const weightOf = (type, base) => (nudged.has(type) ? 1.5 : base);
    const cats = index.cats;
    const items = index.items;
    const top = [];

    for (let i = 0; i < items.length; i++) {
        const item = items[i];
        const match = scoreMatch(item.norm, item.marketCatNorm, effectiveQuery, contentQuery, allTokens, contentTokens, longestFirst);
        if (!match) continue;
        const base = match.score;

        if (item.marketCat >= 0) {
            insertTop(top, {
                title: item.name,
                url: '/item/' + item.id,
                type: 'item',
                iconId: item.id,
                category: cats[item.marketCat] || 'item',
                score: base * weightOf('item', 1.0),
            }, MAX_HITS);
        }
        // Only surface recipe/scrip/venture docs when the item title itself matched,
        // mirroring ultros-search where their category field is not indexed.
        if (match.matchedTitle) {
            if (item.recipeId > 0) {
                insertTop(top, {
                    title: item.name,
                    url: '/recipe/' + item.recipeId,
                    type: 'recipe',
                    iconId: item.id,
                    category: item.recipeCat >= 0 ? cats[item.recipeCat] : 'recipe',
                    score: base * weightOf('recipe', 0.8),
                }, MAX_HITS);
            }
            if (item.scripCat >= 0) {
                insertTop(top, {
                    title: item.name,
                    url: '/scrip-sources?item=' + item.id,
                    type: 'scrip source',
                    iconId: item.id,
                    category: cats[item.scripCat] || 'scrip source',
                    score: base * weightOf('scrip source', 0.75),
                }, MAX_HITS);
            }
            if (item.ventureCat >= 0) {
                insertTop(top, {
                    title: item.name,
                    url: '/venture-analyzer?item=' + item.id,
                    type: 'venture',
                    iconId: item.id,
                    category: cats[item.ventureCat] || 'venture',
                    score: base * weightOf('venture', 0.7),
                }, MAX_HITS);
            }
        }
    }

    const other = index.other;
    const tools = [];
    for (let i = 0; i < other.length; i++) {
        const entry = other[i];
        if (entry.kind === 5 || entry.kind === 6) {
            if (tools.length >= MAX_TOOLS) continue;
            if (entry.norm.indexOf(effectiveQuery) !== -1 || (entry.extra && entry.extra.indexOf(effectiveQuery) !== -1)) {
                tools.push({
                    title: entry.title,
                    url: entry.url,
                    type: entry.type,
                    iconId: 0,
                    category: entry.category || entry.type,
                    starts: entry.norm.startsWith(effectiveQuery),
                    score: 0,
                });
            }
            continue;
        }
        const match = scoreMatch(entry.norm, entry.extra, effectiveQuery, contentQuery, allTokens, contentTokens, longestFirst);
        if (!match) continue;
        const baseWeight = entry.type === 'scrip source' ? 0.75 : 1.0;
        insertTop(top, {
            title: entry.title,
            url: entry.url,
            type: entry.type,
            iconId: entry.iconId,
            category: entry.category || entry.type,
            score: match.score * weightOf(entry.type, baseWeight),
        }, MAX_HITS);
    }

    if (tools.length > 0) {
        // Mirror controls.rs: exact tool title prefixes lead the list; keyword
        // matches blend into the remaining slots without displacing top items.
        const exactTool = tools.some(t => t.starts);
        if (exactTool) {
            return [...tools, ...top].slice(0, MAX_HITS);
        }
        const keep = Math.min(top.length, MAX_HITS - Math.min(tools.length, 2));
        return [...top.slice(0, keep), ...tools].slice(0, MAX_HITS);
    }
    return top;
}

export function searchIndex(index, rawQuery) {
    if (!index) return [];
    const direct = runSearch(index, rawQuery, false);
    if (direct.length > 0) return direct;
    const normalized = normalizeText(rawQuery);
    const tokens = normalized ? normalized.split(' ') : [];
    if (tokens.some(t => singularContent(t) !== t)) {
        return runSearch(index, rawQuery, true);
    }
    return [];
}

function optionId(url) {
    return 'tc-hit-' + url.replace(/[^a-zA-Z0-9_-]+/g, '-').replace(/^-+|-+$/g, '');
}

function linkModeFor(hit) {
    return INTENT_TYPES.has(hit.type) && !NO_INTENT_URLS.has(hit.url) ? 'intent' : null;
}

function ensureIndex(url, download) {
    if (!url || (url === cachedUrl && cachedFailed)) return Promise.resolve(null);
    if (url === cachedUrl && cachedIndex) return Promise.resolve(cachedIndex);
    if (url === cachedUrl && cachedPromise) return cachedPromise;
    cachedUrl = url;
    cachedIndex = null;
    cachedFailed = false;
    cachedPromise = (download ?? fetch(url, {
        credentials: 'omit',
        referrerPolicy: 'no-referrer',
    })).then(response => {
        if (!response?.ok || response.redirected) throw new Error('Search index unavailable');
        return response.json();
    }).then(raw => {
        const prepared = prepareIndex(raw);
        if (!prepared) throw new Error('Invalid search index');
        if (cachedUrl === url) cachedIndex = prepared;
        return prepared;
    }).catch(() => {
        if (cachedUrl === url) cachedFailed = true;
        return null;
    });
    return cachedPromise;
}

export function setup(find, loadRuntime, signal, download, prefetch) {
    const box = find.form.querySelector('#tc-suggestions');
    const localPane = document.createElement('div');
    localPane.className = 'tc-local-hits';
    const remotePane = document.createElement('div');
    remotePane.className = 'tc-remote-hits';
    remotePane.hidden = true;
    box.replaceChildren(localPane, remotePane);

    find.setAttribute('role', 'combobox');
    find.setAttribute('aria-controls', box.id);
    find.setAttribute('aria-autocomplete', 'list');
    find.setAttribute('aria-expanded', 'false');

    const indexUrl = find.dataset.searchIndex || '';
    const rowCache = new Map();

    let term = '';
    let seq = 0;
    let mode = 'none'; // 'none' | 'local' | 'remote'
    let selectedUrl = '';
    let hovering = false;
    let fallbackTimer = 0;
    let remoteReady = null;
    let remotePanel = null;
    let remoteSend = null;
    let remoteObserver = null;
    let remoteActiveTerm = '';

    const indexReady = ensureIndex(indexUrl, download);
    indexReady.then(index => {
        if (!index || signal.aborted || !term) return;
        // Never rug-pull an already visible list or active hover/selection.
        if (!box.hidden || hovering || selectedUrl) return;
        const hits = searchIndex(index, term);
        if (hits.length > 0) {
            cancelRemote();
            renderLocal(term, hits);
        }
    });

    function activePane() {
        return mode === 'remote' ? remotePane : localPane;
    }

    function options() {
        return [...activePane().querySelectorAll('a[role=option]')];
    }

    function applySelection(url) {
        const list = options();
        let active = null;
        if (url) {
            for (const a of list) {
                if (a.getAttribute('href') === url) {
                    active = a;
                    break;
                }
            }
        }
        selectedUrl = active ? url : '';
        for (const a of list) a.setAttribute('aria-selected', String(a === active));
        if (!active) {
            find.removeAttribute('aria-activedescendant');
            return;
        }
        find.setAttribute('aria-activedescendant', active.id);
        active.scrollIntoView({ block: 'nearest' });
    }

    function buildRow(hit) {
        const a = document.createElement('a');
        a.id = optionId(hit.url);
        a.setAttribute('role', 'option');
        a.tabIndex = -1;
        a.setAttribute('aria-selected', 'false');
        a.setAttribute('href', hit.url);
        const linkMode = linkModeFor(hit);
        if (linkMode) a.dataset.topcoatLink = linkMode;

        const main = document.createElement('span');
        main.className = 'tc-hit-main';
        if (hit.iconId > 0) {
            const img = document.createElement('img');
            img.width = 24;
            img.height = 24;
            img.alt = '';
            img.decoding = 'async';
            img.src = '/static/itemicon/' + hit.iconId + '?size=Small';
            main.append(img);
        }
        const label = document.createElement('span');
        label.textContent = hit.title;
        main.append(label);

        const cat = document.createElement('small');
        cat.textContent = hit.category || hit.type;
        a.append(main, cat);
        return a;
    }

    function renderLocal(query, hits) {
        mode = 'local';
        remotePane.hidden = true;
        localPane.hidden = false;

        const nextNodes = [];
        const keep = new Set();
        for (const hit of hits) {
            if (!localResult(hit.url)) continue;
            keep.add(hit.url);
            let node = rowCache.get(hit.url);
            if (!node) {
                node = buildRow(hit);
                rowCache.set(hit.url, node);
            }
            node.dataset.query = query;
            nextNodes.push(node);
        }

        if (nextNodes.length === 0) {
            const empty = document.createElement('p');
            empty.className = 'tc-suggest-empty';
            empty.dataset.query = query;
            empty.setAttribute('role', 'status');
            empty.textContent = `No quick matches for “${query}”. Press Enter to search all items.`;
            localPane.replaceChildren(empty);
        } else {
            // Reconcile keyed nodes in-place so persistent matches keep their
            // exact DOM elements and loaded icon images without flicker.
            for (const child of [...localPane.children]) {
                if (child.localName !== 'a' || !keep.has(child.getAttribute('href'))) {
                    child.remove();
                }
            }
            for (let i = 0; i < nextNodes.length; i++) {
                const want = nextNodes[i];
                const cur = localPane.children[i];
                if (cur !== want) localPane.insertBefore(want, cur || null);
            }
        }

        // Bound cached row nodes so long sessions don't retain unbounded detached anchors.
        if (rowCache.size > 96) {
            for (const key of rowCache.keys()) {
                if (!keep.has(key)) rowCache.delete(key);
                if (rowCache.size <= 64) break;
            }
        }

        delete box.dataset.stale;
        box.hidden = false;
        find.setAttribute('aria-expanded', 'true');
        applySelection(selectedUrl);
    }

    function ensureRemote() {
        if (remoteReady) return remoteReady;
        const tpl = find.form.querySelector('#tc-search-panel');
        if (!tpl) return Promise.resolve(false);
        remoteReady = loadRuntime().then(runtime => {
            if (signal.aborted) return false;
            remotePane.replaceChildren(tpl.content.cloneNode(true));
            runtime.mount(remotePane, signal);
            remotePanel = remotePane.firstElementChild;
            remoteSend = runtime.send;
            remoteObserver = new MutationObserver(syncRemote);
            remoteObserver.observe(remotePanel, { childList: true, subtree: true, attributeFilter: ['data-query'] });
            return true;
        }).catch(() => {
            remoteReady = null;
            return false;
        });
        return remoteReady;
    }

    function syncRemote() {
        if (signal.aborted || mode !== 'remote' || !remotePanel) return;
        const first = remotePanel.firstElementChild;
        if (!term || first?.dataset.query !== term) return;
        // Respect active pointer hover or keyboard selection when already showing fresh results.
        if (!box.hidden && !box.dataset.stale && (hovering || selectedUrl)) return;
        delete box.dataset.stale;
        localPane.hidden = true;
        remotePane.hidden = false;
        box.hidden = false;
        find.setAttribute('aria-expanded', 'true');
        applySelection(selectedUrl);
    }

    function cancelRemote() {
        if (fallbackTimer) {
            clearTimeout(fallbackTimer);
            fallbackTimer = 0;
        }
        if (remotePanel && remoteSend && remoteActiveTerm) {
            remoteActiveTerm = '';
            remoteSend(remotePanel, 'suggest', '');
        }
    }

    function scheduleRemote(query, token, delayMs) {
        if (fallbackTimer) {
            clearTimeout(fallbackTimer);
            fallbackTimer = 0;
        }
        fallbackTimer = setTimeout(() => {
            fallbackTimer = 0;
            if (signal.aborted || token !== seq || term !== query) return;
            // If the local index finished during the delay and has hits, prefer local!
            if (cachedIndex && cachedUrl === indexUrl) {
                const hits = searchIndex(cachedIndex, query);
                if (hits.length > 0) {
                    renderLocal(query, hits);
                    return;
                }
            }
            mode = 'remote';
            ensureRemote().then(ok => {
                if (!ok || signal.aborted || token !== seq || term !== query) return;
                remoteActiveTerm = query;
                remoteSend(remotePanel, 'suggest', query);
                syncRemote();
            });
        }, delayMs);
    }

    function hide() {
        seq++;
        term = '';
        mode = 'none';
        hovering = false;
        cancelRemote();
        delete box.dataset.stale;
        box.hidden = true;
        find.setAttribute('aria-expanded', 'false');
        applySelection('');
    }

    function search(text, waited = 0) {
        const next = text.trim();
        if (!next) {
            hide();
            return;
        }
        seq++;
        const token = seq;
        term = next;
        hovering = false;
        // Count time loading this module toward the pause after typing.
        const delay = Math.max(0, FALLBACK_DELAY_MS - waited);

        if (cachedIndex && cachedUrl === indexUrl) {
            const hits = searchIndex(cachedIndex, next);
            if (hits.length > 0) {
                cancelRemote();
                renderLocal(next, hits);
                return;
            }
            // Zero local matches: clear stale selection immediately so Enter cannot
            // follow an old hit, dim any visible prior results, and let server
            // fuzzy search try for >=3 chars.
            applySelection('');
            if (next.length >= 3) {
                if (!box.hidden) box.dataset.stale = 'true';
                scheduleRemote(next, token, delay);
            } else {
                cancelRemote();
                renderLocal(next, []);
            }
            return;
        }

        // Index still loading or unavailable: fall back to the server shard while
        // keeping any visible list dimmed (never flashing shut) and clearing
        // selection so Enter cannot follow a stale item.
        if (selectedUrl) applySelection('');
        if (!box.hidden) box.dataset.stale = 'true';
        if (remotePanel && remotePanel.firstElementChild?.dataset.query === next) {
            mode = 'remote';
            syncRemote();
            return;
        }
        scheduleRemote(next, token, delay);
    }

    box.addEventListener('pointerenter', () => { hovering = true; }, { signal });
    box.addEventListener('pointerleave', () => { hovering = false; }, { signal });

    signal.addEventListener('abort', () => {
        if (fallbackTimer) clearTimeout(fallbackTimer);
        remoteObserver?.disconnect();
    }, { once: true });

    // Keyboard selection leaves focus on the input. Give the highlighted
    // link the same head start as a focused link, never the partial query.
    function select(link) {
        applySelection(link.getAttribute('href') || '');
        if (link.dataset.topcoatLink === 'intent') prefetch?.(link);
    }
    find.addEventListener('keydown', e => {
        if (e.isComposing) return;
        if (box.hidden) {
            if (e.key === 'ArrowDown' && find.value.trim().length >= 2) {
                e.preventDefault();
                search(find.value.trim());
                const list = options();
                if (list.length > 0) select(list[0]);
            }
            return;
        }
        if (box.dataset.stale) return;
        const list = options();
        const n = list.length;
        if (!n) return;
        const currentIndex = selectedUrl ? list.findIndex(a => a.getAttribute('href') === selectedUrl) : -1;
        if (e.key === 'Enter' && currentIndex >= 0) {
            e.preventDefault();
            cancelRemote();
            list[currentIndex].click();
        } else if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
            e.preventDefault();
            const nextIndex = e.key === 'ArrowDown'
                ? (currentIndex + 1) % n
                : currentIndex <= 0 ? n - 1 : currentIndex - 1;
            select(list[nextIndex]);
        }
    }, { signal });

    return { hide, search };
}
