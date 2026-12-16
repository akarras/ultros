// The template and method are emitted by the server for the selected
// public operation. Typing updates the example. Only submit can run it.
const PREVIEW = 24 * 1024;
const LIMIT = 256 * 1024;

export function requestPath(template, fields) {
    const params = new URLSearchParams();
    let path = template;
    for (const {dataset, value} of fields) {
        const name = dataset.param;
        const raw = value.trim();
        if (dataset.in === 'path') {
            if (!raw || raw === '.' || raw === '..') throw new Error('Enter a valid ' + name + '.');
            const part = encodeURIComponent(raw).replaceAll('%2C', ',');
            path = path.replace('{'+name+'}', () => part);
        } else if (dataset.in === 'query' && raw) {
            params.append(name, raw);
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
    for (const button of form.querySelectorAll('[data-copy-code]')) {
        if (!navigator.clipboard?.writeText) continue;
        button.hidden = false;
        button.addEventListener('click', async () => {
            const status = one('#tc-copy-status');
            const previous = button.innerText;
            try {
                await navigator.clipboard.writeText(one('#'+button.dataset.copyCode).textContent);
                status.textContent = button.textContent = 'Copied';
            } catch {
                status.textContent = button.textContent = 'Select text to copy';
            }
            button.disabled = true;
            setTimeout(()=>{ button.disabled=false; button.textContent=previous; status.textContent=''; }, 2000);
        });
    }
    const submit = one('button[type=submit]');
    if (!submit || !['GET','POST'].includes(method)) return;
    const fields = form.querySelectorAll('[data-param]');
    const editor = one('textarea');
    const result = one('#tc-result');
    const payload = one('#tc-payload code');
    const status = one('#tc-result-status');
    const expand = one('[data-expand]');
    let active, expanded = false, content = '';
    const path = () => requestPath(template, fields);
    function reset() {
        if (active) active.abort();
        result.hidden = true;
        status.textContent = '';
        payload.textContent = content = '';
        expanded = false;
        try { command.textContent = example(base + path(),method,editor?.value || ''); }
        catch(error) { command.textContent = error.message; }
    }
    function show() {
        const short = !expanded && content.length > PREVIEW;
        const boundary = /[\uD800-\uDBFF]/.test(content[PREVIEW-1]) ? PREVIEW-1 : PREVIEW;
        payload.textContent = short ? content.slice(0,boundary) + '\n…' : content;
        expand.hidden = content.length <= PREVIEW;
        expand.textContent = short ? 'Show more' : 'Show less';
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
                if (body) {
                    try { JSON.parse(body); }
                    catch { throw new Error('Enter valid JSON for the request body.'); }
                }
            }
        } catch (error) {status.textContent=error.message;return;}
        active = new AbortController();
        let expired = false;
        const timer = setTimeout(()=>{expired=true;active.abort();},30000);
        submit.textContent = 'Cancel';
        status.textContent = 'Requesting data…';
        const start = performance.now();
        try {
            const headers = {Accept:'application/json, text/plain;q=0.9'};
            if (body) headers['Content-Type']='application/json';
            const response = await fetch(url,{method,headers,body,signal:active.signal,
                credentials:'omit',mode:'same-origin',redirect:'error'});
            const {text,size,truncated} = await boundedResponse(response);
            if (active.signal.aborted) return;
            const type = response.headers.get('content-type')?.split(';')[0] || 'Unknown type';
            status.textContent = [response.status,response.statusText].join(' ').trim() +
                ' · ' + type + ' · '+Math.round(performance.now()-start)+' ms · ' +
                (truncated ? 'Preview limited to 256 KiB' : size.toLocaleString()+' bytes');
            content = text || '(empty response)';
            show();
        } catch {
            status.textContent = expired ? 'Request timed out.' : active.signal.aborted ?
                'Request cancelled.' : 'Could not load the response. Check your connection and try again.';
        } finally {
            clearTimeout(timer);
            active = null;
            submit.textContent = 'Send request';
        }
    });
    submit.hidden = false;
}
