// advanced::url binds a Topcoat query to the exact Classic view it opened.
// An edit, a world switch or a shared link with a stale fragment must use the
// live Classic query instead. The fragment can never select a destination.
const analyzer = /^\/(?:flip-finder|vendor-resale|vendor-sell|recipe-analyzer|fc-crafting-analyzer|leve-analyzer|trends|scrip-sources|venture-analyzer)(?:\/\p{L}+)?$/u;
const fields = new Set((
    'rank dir page metrics gf col-widths research window q profit sales roi job buy subcrafts hq crystals ' +
    'max-cost min-level max-level all-levels vel cost-basis sell-scope revenue suspicious sold-only partial ' +
    'last-sold outliers on-hand category tax quality method item reward retainer-job scrip prices sold max-roi ' +
    'scan ppd min-buy source confidence min-volume drift next cross Europe Japan North-America Oceania'
).split(' '));

export function restore(url) {
    const hash = url.hash;
    if (!hash.startsWith('#tc-back=')) return;
    url.hash = '';
    if (hash.length > 8192 || !url.search.startsWith('?full=1&v=1&')) return;
    // URL.pathname escapes world names such as 红玉海. Check the decoded
    // letters, then match the byte-for-byte URL in the fragment below.
    try {
        if (!analyzer.test(decodeURIComponent(url.pathname))) return;
    } catch { return; }
    const prefix = '#tc-back=' + url.pathname + url.search + '!';
    if (!hash.startsWith(prefix)) return;
    const raw = hash.slice(prefix.length);
    const query = new URLSearchParams(raw);
    if (query.toString() !== raw || !query.get('rank')) return;
    const seen = new Set();
    for (const key of query.keys()) {
        if (!fields.has(key) || seen.has(key)) return;
        seen.add(key);
    }
    if (url.searchParams.has('lang')) query.set('lang', url.searchParams.get('lang'));
    url.search = query.toString();
}
