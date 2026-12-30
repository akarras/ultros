// Zero-dependency locale, Intl formatting, and dictionary helper for Topcoat scripts.
const SUPPORTED = new Set(['en', 'ja', 'de', 'fr', 'cn', 'ko', 'tc']);
const numCache = new Map();
const dateCache = new Map();
let loadedLocale = null;
let strings = Object.create(null);
let inflight = null;

function normalize(raw) {
    if (!raw || typeof raw !== 'string') return 'en';
    const trimmed = raw.trim().toLowerCase().replace(/_/g, '-');
    if (SUPPORTED.has(trimmed)) return trimmed;
    const parts = trimmed.split('-');
    if (parts[0] === 'zh') {
        if (parts.includes('hant')) return 'tc';
        if (parts.includes('hans')) return 'cn';
        if (parts.some(p => p === 'tw' || p === 'hk' || p === 'mo')) return 'tc';
        return 'cn';
    }
    return SUPPORTED.has(parts[0]) ? parts[0] : 'en';
}

export function locale() {
    const root = typeof document !== 'undefined' ? document.documentElement : null;
    return normalize(root?.dataset?.locale || root?.lang || 'en');
}

export function bcp47(loc = locale()) {
    const code = normalize(loc);
    if (code === 'cn') return 'zh-Hans';
    if (code === 'tc') return 'zh-Hant';
    return code;
}

function optsKey(opts) {
    if (!opts) return '';
    return JSON.stringify(Object.keys(opts).sort().map(k => [k, opts[k]]));
}

function cached(cache, Ctor, tag, opts) {
    const key = `${tag}|${optsKey(opts)}`;
    let fmt = cache.get(key);
    if (!fmt) {
        if (cache.size >= 64) cache.clear();
        fmt = new Ctor(tag, opts);
        cache.set(key, fmt);
    }
    return fmt;
}

export function fmtNum(n, opts) {
    return cached(numCache, Intl.NumberFormat, bcp47(), opts).format(n);
}

export function fmtDate(date, opts) {
    const value = date instanceof Date ? date : new Date(date);
    if (Number.isNaN(value.getTime())) return '';
    return cached(dateCache, Intl.DateTimeFormat, bcp47(), opts).format(value);
}

// A previous page's strings can still be cached during in-place navigation.
const ready = () => loadedLocale === locale();
export function t(key, vars, fallback) {
    const template = ready() && Object.hasOwn(strings, key) ? strings[key] : (fallback !== undefined ? fallback : key);
    if (!vars || typeof template !== 'string') return template;
    return template.replace(/\{\{\s*([a-zA-Z0-9_]+)\s*\}\}/g, (match, name) =>
        Object.hasOwn(vars, name) && vars[name] !== undefined && vars[name] !== null ? String(vars[name]) : match);
}

export function loadStrings(revision = '') {
    const loc = locale();
    if (loadedLocale === loc) return Promise.resolve(strings);
    if (inflight && inflight.loc === loc) return inflight.promise;
    const suffix = !revision ? '' : revision.startsWith('?') ? revision : `?v=${encodeURIComponent(revision)}`;
    const url = `/static/workspace-i18n/${loc}.json${suffix}`;
    const promise = fetch(url)
        .then(res => (res.ok ? res.json() : null))
        .then(data => {
            if (loc === locale() && data && typeof data === 'object' && !Array.isArray(data)) {
                const next = Object.create(null);
                for (const [k, v] of Object.entries(data)) {
                    if (typeof v === 'string') next[k] = v;
                }
                strings = next;
                loadedLocale = loc;
                globalThis.document?.dispatchEvent?.(new Event('ultros:translations'));
            }
            return strings;
        })
        .catch(() => strings)
        .finally(() => { if (inflight?.promise === promise) inflight = null; });
    inflight = { loc, promise };
    return promise;
}

if (typeof globalThis !== 'undefined') {
    globalThis.__ultrosI18n = { locale, bcp47, fmtNum, fmtDate, t, loadStrings, ready };
}
