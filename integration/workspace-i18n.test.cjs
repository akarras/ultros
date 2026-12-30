'use strict';

const { test } = require('node:test');
const assert = require('node:assert/strict');
const path = require('node:path');
const { pathToFileURL } = require('node:url');

const moduleUrl = pathToFileURL(
    path.join(__dirname, '../ultros/static/workspace-i18n.js'),
).href;

let seq = 0;
function loadFresh() {
    // Bust Node's ESM module cache per test so cached formatters & strings stay isolated.
    return import(`${moduleUrl}?t=${++seq}`);
}

function setDocument(attrs = {}) {
    globalThis.document = {
        documentElement: {
            dataset: attrs.dataset ?? {},
            lang: attrs.lang ?? '',
        },
    };
}

test('locale() reads dataset.locale, falls back to lang, and normalizes all supported codes', async () => {
    const prevDoc = globalThis.document;
    try {
        const i18n = await loadFresh();
        delete globalThis.document;
        assert.equal(i18n.locale(), 'en');

        for (const [attrs, expected] of [
            [{ dataset: { locale: 'ja' }, lang: 'en' }, 'ja'],
            [{ dataset: { locale: 'cn' }, lang: 'zh-Hans' }, 'cn'],
            [{ dataset: { locale: 'tc' }, lang: 'zh-Hant' }, 'tc'],
            [{ dataset: {}, lang: 'de-DE' }, 'de'],
            [{ dataset: {}, lang: 'fr-CA' }, 'fr'],
            [{ dataset: {}, lang: 'ko-KR' }, 'ko'],
            [{ dataset: {}, lang: 'zh-Hans' }, 'cn'],
            [{ dataset: {}, lang: 'zh-CN' }, 'cn'],
            [{ dataset: {}, lang: 'zh-Hant' }, 'tc'],
            [{ dataset: {}, lang: 'zh-TW' }, 'tc'],
            [{ dataset: {}, lang: 'zh-HK' }, 'tc'],
            [{ dataset: {}, lang: 'zh-MO' }, 'tc'],
            [{ dataset: {}, lang: 'zh' }, 'cn'],
            [{ dataset: {}, lang: 'es-ES' }, 'en'],
            [{ dataset: { locale: 'invalid' }, lang: '' }, 'en'],
        ]) {
            setDocument(attrs);
            assert.equal(i18n.locale(), expected, JSON.stringify(attrs));
        }
    } finally {
        globalThis.document = prevDoc;
    }
});

test('bcp47() maps cn/tc to zh-Hans/zh-Hant and keeps other locales as identity', async () => {
    const prevDoc = globalThis.document;
    try {
        const i18n = await loadFresh();
        assert.equal(i18n.bcp47('en'), 'en');
        assert.equal(i18n.bcp47('ja'), 'ja');
        assert.equal(i18n.bcp47('de'), 'de');
        assert.equal(i18n.bcp47('fr'), 'fr');
        assert.equal(i18n.bcp47('ko'), 'ko');
        assert.equal(i18n.bcp47('cn'), 'zh-Hans');
        assert.equal(i18n.bcp47('tc'), 'zh-Hant');

        // Default argument reads document.documentElement.
        setDocument({ dataset: { locale: 'tc' } });
        assert.equal(i18n.bcp47(), 'zh-Hant');
        setDocument({ dataset: { locale: 'cn' } });
        assert.equal(i18n.bcp47(), 'zh-Hans');
    } finally {
        globalThis.document = prevDoc;
    }
});

test('fmtNum() formats numbers per locale and caches Intl.NumberFormat instances', async () => {
    const prevDoc = globalThis.document;
    const OrigNumberFormat = Intl.NumberFormat;
    let constructed = 0;
    Intl.NumberFormat = function (...args) {
        constructed += 1;
        return new OrigNumberFormat(...args);
    };
    try {
        const i18n = await loadFresh();
        setDocument({ dataset: { locale: 'en' } });
        assert.equal(i18n.fmtNum(1234567), '1,234,567');
        assert.equal(i18n.fmtNum(9876543), '9,876,543');
        assert.equal(constructed, 1, 'identical locale + default opts should reuse cached formatter');

        // Equivalent options in different key order hit the same cache entry.
        const a = i18n.fmtNum(12.345, { minimumFractionDigits: 1, maximumFractionDigits: 1 });
        const b = i18n.fmtNum(56.789, { maximumFractionDigits: 1, minimumFractionDigits: 1 });
        assert.equal(a, '12.3');
        assert.equal(b, '56.8');
        assert.equal(constructed, 2);

        // German uses '.' grouping separator.
        setDocument({ dataset: { locale: 'de' } });
        assert.equal(i18n.fmtNum(1234567), new OrigNumberFormat('de').format(1234567));

        // Simplified & Traditional Chinese compact notation differ (万 vs 萬).
        const compactOpts = { notation: 'compact' };
        setDocument({ dataset: { locale: 'cn' } });
        const cnCompact = i18n.fmtNum(10000, compactOpts);
        assert.equal(cnCompact, new OrigNumberFormat('zh-Hans', compactOpts).format(10000));

        setDocument({ dataset: { locale: 'tc' } });
        const tcCompact = i18n.fmtNum(10000, compactOpts);
        assert.equal(tcCompact, new OrigNumberFormat('zh-Hant', compactOpts).format(10000));
        assert.notEqual(cnCompact, tcCompact, 'cn (zh-Hans) and tc (zh-Hant) compact formatting should differ');
    } finally {
        Intl.NumberFormat = OrigNumberFormat;
        globalThis.document = prevDoc;
    }
});

test('fmtDate() formats dates across locales including cn/tc and caches Intl.DateTimeFormat', async () => {
    const prevDoc = globalThis.document;
    const OrigDateTimeFormat = Intl.DateTimeFormat;
    let constructed = 0;
    Intl.DateTimeFormat = function (...args) {
        constructed += 1;
        return new OrigDateTimeFormat(...args);
    };
    try {
        const i18n = await loadFresh();
        const sample = new Date('2026-12-18T14:30:00Z');
        const opts = { month: 'short', day: 'numeric', timeZone: 'UTC' };

        setDocument({ dataset: { locale: 'en' } });
        const enOut = i18n.fmtDate(sample, opts);
        assert.equal(enOut, new OrigDateTimeFormat('en', opts).format(sample));
        assert.equal(i18n.fmtDate('2026-12-18T14:30:00Z', opts), enOut);
        assert.equal(constructed, 1, 'identical locale + opts should reuse cached DateTimeFormat');

        // Invalid date returns empty string without throwing.
        assert.equal(i18n.fmtDate('not-a-date', opts), '');

        // Chinese weekday formatting distinguishes zh-Hans (周五/星期五) and zh-Hant (週五/星期五) or month/era formatting.
        const cnOpts = { year: 'numeric', month: 'long', day: 'numeric', weekday: 'short', timeZone: 'UTC' };
        setDocument({ dataset: { locale: 'cn' } });
        const cnDate = i18n.fmtDate(sample, cnOpts);
        assert.equal(cnDate, new OrigDateTimeFormat('zh-Hans', cnOpts).format(sample));

        setDocument({ dataset: { locale: 'tc' } });
        const tcDate = i18n.fmtDate(sample, cnOpts);
        assert.equal(tcDate, new OrigDateTimeFormat('zh-Hant', cnOpts).format(sample));
        assert.notEqual(cnDate, tcDate, 'cn (zh-Hans) and tc (zh-Hant) weekday formatting should differ');
    } finally {
        Intl.DateTimeFormat = OrigDateTimeFormat;
        globalThis.document = prevDoc;
    }
});

test('t() and loadStrings() interpolate variables, handle fallbacks, and cache per locale', async () => {
    const prevDoc = globalThis.document;
    const prevFetch = globalThis.fetch;
    const requested = [];
    globalThis.fetch = async (url) => {
        requested.push(url);
        if (url.includes('/ja.json')) {
            return {
                ok: true,
                async json() {
                    return { copy: 'コピー', greet: 'ようこそ {{ name }}さん ({{count}})' };
                },
            };
        }
        if (url.includes('/de.json')) {
            return { ok: false, status: 500 };
        }
        return {
            ok: true,
            async json() {
                return { copy: 'Copy' };
            },
        };
    };
    try {
        const i18n = await loadFresh();
        setDocument({ dataset: { locale: 'ja' } });

        // Fallback before strings load.
        assert.equal(i18n.t('copy', null, 'Copy'), 'Copy');
        assert.equal(i18n.t('missing_key'), 'missing_key');
        assert.equal(i18n.t('toString', null, 'safe'), 'safe');
        assert.equal(i18n.t('hello', { name: 'Tataru' }, 'Hi {{name}}'), 'Hi Tataru');

        // Concurrent loads deduplicate into a single fetch.
        await Promise.all([i18n.loadStrings('?v=abc123'), i18n.loadStrings('?v=abc123')]);
        assert.deepEqual(requested, ['/static/workspace-i18n/ja.json?v=abc123']);
        assert.equal(i18n.t('copy', null, 'Copy'), 'コピー');
        assert.equal(i18n.t('greet', { name: 'ヒカセン', count: 3 }), 'ようこそ ヒカセンさん (3)');
        assert.equal(i18n.t('greet', { name: 'ヒカセン' }), 'ようこそ ヒカセンさん ({{count}})');

        // Subsequent load for same locale uses cache.
        await i18n.loadStrings('?v=abc123');
        assert.equal(requested.length, 1);

        // A failed switch must never display the previous locale's labels.
        setDocument({ dataset: { locale: 'de' } });
        await i18n.loadStrings('rev42');
        assert.equal(requested[1], '/static/workspace-i18n/de.json?v=rev42');
        assert.equal(i18n.t('copy', null, 'Copy'), 'Copy');
        setDocument({ dataset: { locale: 'ja' } });
        assert.equal(i18n.t('copy', null, 'Copy'), 'コピー');
    } finally {
        globalThis.fetch = prevFetch;
        globalThis.document = prevDoc;
    }
});
