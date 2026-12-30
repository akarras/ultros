// The template and method are emitted by the server for the selected
// public operation. Typing updates the example. Only submit can run it.
const PREVIEW = 24 * 1024;
const LIMIT = 256 * 1024;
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

export function requestPath(template, fields) {
    const params = new URLSearchParams();
    let path = template;
    for (const {dataset, value, required} of fields) {
        const name = dataset.param;
        const raw = value.trim();
        if (dataset.in === 'path') {
            if (!raw || raw === '.' || raw === '..') throw new Error('Enter a valid ' + name + '.');
            const part = encodeURIComponent(raw).replaceAll('%2C', ',');
            path = path.replace('{'+name+'}', () => part);
        } else if (dataset.in === 'query') {
            if (required && !raw) throw new Error('Enter a valid ' + name + '.');
            if (raw) params.append(name, raw);
        }
    }
    if (!path.startsWith('/api/v1/') || /[{}\\?#\s]/.test(path) || /\/\.{1,2}(?:\/|$)/.test(path)) {
        throw new Error('Invalid API path.');
    }
    return path + (params.size ? '?' + params : '');
}

const quote = value => "'" + value.replaceAll("'", "'\\''") + "'";

export function example(url, method, body) {
    if (method === 'GET') return 'curl -s ' + quote(url);
    const text = body.trim();
    // Keep large integers as supplied. JSON.parse followed by stringify can
    // round Discord IDs and other 64-bit values.
    return 'curl -s -X POST ' + quote(url) +
        " \\\n  -H 'Content-Type: application/json'" + (text ? ' \\\n  -d ' + quote(text) : '');
}

export async function boundedResponse(response) {
    const reader = response.body?.getReader();
    if (!reader) return {text: '', size: 0, truncated: false};
    const decoder = new TextDecoder();
    let size = 0, text = '', truncated = false;
    try {
        for (;;) {
            const {value, done} = await reader.read();
            if (done) break;
            const part = value.subarray(0, LIMIT-size);
            text += decoder.decode(part, {stream:true});
            size += part.byteLength;
            if (part.byteLength < value.byteLength) {
                truncated = true;
                await reader.cancel().catch(()=>{});
                break;
            }
        }
        if (!truncated) text += decoder.decode();
        return {text, size, truncated};
    } finally {
        reader.releaseLock();
    }
}

export function enable(form) {
    const {method, template, base} = form.dataset;
    const one = s => form.querySelector(s);
    const command = one('#tc-command code');
    let content = '', preview = '', copyResponse, fullResponse;
    for (const button of form.querySelectorAll('[data-copy-code]')) {
        if (!navigator.clipboard?.writeText) continue;
        const response = button.dataset.copyCode === 'tc-payload';
        if (response) copyResponse = button;
        else button.hidden = false;
        button.addEventListener('click', async () => {
            const status = one('#tc-copy-status');
            const previous = button.innerText;
            try {
                // Copy the original response, never the ellipsis in the collapsed preview.
                if (response && fullResponse && navigator.clipboard.write && globalThis.ClipboardItem) {
                    const plain = fullResponse.slice(0, fullResponse.size, 'text/plain');
                    await navigator.clipboard.write([new ClipboardItem({'text/plain':plain})]);
                } else {
                    const text = response && fullResponse ? await fullResponse.text() : content;
                    await navigator.clipboard.writeText(response ? text : command.textContent);
                }
                status.textContent = button.textContent = t('copied', 'Copied');
            } catch {
                status.textContent = button.textContent = form.dataset.copyFailed || 'Select text to copy';
            }
            button.disabled = true;
            setTimeout(()=>{ button.disabled=false; button.textContent=previous; status.textContent=''; }, 2000);
        });
    }
    const submit = one('button[type=submit]');
    if (!submit || !['GET','POST'].includes(method)) return;
    const submitLabel = submit.textContent.trim() || t('try_it_out', 'Send request');
    const fields = form.querySelectorAll('[data-param]');
    const editor = one('textarea');
    const result = one('#tc-result');
    const payload = one('#tc-payload code');
    const status = one('#tc-result-status');
    const expand = one('[data-expand]');
    const showMoreLabel = expand.textContent.trim() || t('show_more', 'Show more');
    let active, expanded = false, summary = '', notice = '';
    const path = () => requestPath(template, fields);
    function reset() {
        if (active) active.abort();
        result.hidden = true;
        status.textContent = '';
        payload.textContent = content = preview = '';
        fullResponse = null;
        if (copyResponse) copyResponse.hidden = true;
        expanded = false;
        try { command.textContent = example(base + path(),method,editor?.value || ''); }
        catch(error) { command.textContent = error.message; }
    }
    function show() {
        const short = !expanded && preview !== content;
        const limit = short ? PREVIEW : LIMIT;
        status.textContent = summary + (short || fullResponse ?
            notice.replace('{shown}',fmtNum(limit/1024)+' KiB') : '');
        payload.textContent = short ? preview + '\n…' : content;
        expand.hidden = preview === content;
        expand.textContent = short ? showMoreLabel : form.dataset.showLess || 'Show less';
        expand.setAttribute('aria-expanded',String(expanded));
        result.hidden = false;
    }
    expand.addEventListener('click',()=>{expanded=!expanded;show();});
    form.addEventListener('input', reset);
    form.addEventListener('submit',async event => {
        event.preventDefault();
        if (active) {active.abort();return;}
        reset();
        let url, body;
        try {
            url = new URL(path(),location.origin);
            if (url.origin!==location.origin) throw new Error('The request must stay on this site.');
            if (method === 'POST') {
                body = editor?.value.trim();
                if (body || editor?.required) {
                    try { JSON.parse(body); }
                    catch { throw new Error('Enter valid JSON for the request body.'); }
                }
            }
        } catch (error) {status.textContent=error.message;return;}
        active = new AbortController();
        let expired = false;
        const timer = setTimeout(()=>{expired=true;active.abort();},30000);
        submit.textContent = t('cancel', 'Cancel');
        status.textContent = form.dataset.sending || 'Requesting data…';
        const start = performance.now();
        try {
            const headers = {Accept:'application/json, text/plain;q=0.9'};
            if (body) headers['Content-Type']='application/json';
            const response = await fetch(url,{method,headers,body,signal:active.signal,
                credentials:'omit',mode:'same-origin',redirect:'error'});
            // Keep the original bytes in a browser-managed Blob only when the
            // user can copy them. Decode at most the expanded preview here.
            const blob = copyResponse ? await response.blob() : null;
            const {text,size,truncated} = await boundedResponse(
                blob ? new Response(blob.slice(0,LIMIT+1)) : response);
            if (active.signal.aborted) return;
            fullResponse = truncated ? blob : null;
            const type = response.headers.get('content-type')?.split(';')[0] || 'Unknown type';
            const bytes = n => fmtNum(n,{style:'unit',unit:'byte',unitDisplay:'short'});
            notice = blob && form.dataset.truncated
                ? ' · ' + form.dataset.truncated.replace('{total}',bytes(blob.size))
                : '';
            summary = [response.status,response.statusText].join(' ').trim() +
                ' · ' + type + ' · '+fmtNum(Math.round(performance.now()-start))+' ms · ' +
                (truncated && !blob ? 'Preview limited to 256 KiB' : bytes(blob?.size ?? size));
            content = text || '(empty response)';
            preview = size <= PREVIEW ? content : new TextDecoder().decode(
                new TextEncoder().encode(text.slice(0,PREVIEW+1)).subarray(0,PREVIEW), {stream:true});
            if (copyResponse) copyResponse.hidden = !text;
            show();
        } catch {
            status.textContent = expired ? 'Request timed out.' : active.signal.aborted ?
                'Request cancelled.' : 'Could not load the response. Check your connection and try again.';
        } finally {
            clearTimeout(timer);
            active = null;
            submit.textContent = submitLabel;
        }
    });
    submit.hidden = false;
}
