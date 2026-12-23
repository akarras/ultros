// Loaded exclusively by the isolated plugin document. Never log requests,
// keep credentials in storage, or put their values in links or form actions.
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
const _df = new Map();
const fmtDate = (d, opts) => {
    if (i18n()?.fmtDate) return i18n().fmtDate(d, opts);
    const v = d instanceof Date ? d : new Date(d);
    if (Number.isNaN(v.getTime())) return '';
    const tag = bcp(), k = opts ? tag + '|' + JSON.stringify(opts) : tag;
    let f = _df.get(k);
    if (!f) { if (_df.size > 16) _df.clear(); _df.set(k, f = new Intl.DateTimeFormat(tag, opts)); }
    return f.format(v);
};
const t = (key, fallback, vars) => (i18n()?.t && i18n().locale?.() !== 'en') ? i18n().t(key, vars, fallback) : fallback;

class ConsentError extends Error {}

function message(status, code) {
    if (status === 401) return 'Your sign-in has expired. Sign in again, then start a new connection.';
    if (status === 429) return 'Too many attempts. Wait a few minutes before trying again.';
    if (code === 'invalid_or_expired_code') return 'That code is incorrect or has expired. Check the code in your game, or start a new connection there.';
    if (code === 'invalid_or_expired_link') return 'This connection link is invalid or has expired. Start a new connection in game, or enter its short code.';
    if (status === 403 || code === 'expired_token') return 'This connection request has expired or your account changed. Start again and compare the code in your game.';
    if (code === 'invalid_approved_scopes') return 'Choose at least one permission. Changes to lists, retainers or gil require the matching read permission.';
    return 'The request could not be completed. Start again to retry.';
}

async function request(path, fields) {
    const response = await fetch('/api/v1/plugin/' + path, {
        method: fields ? 'POST' : 'GET', credentials: 'same-origin', cache: 'no-store', redirect: 'error',
        ...(fields && {body: new URLSearchParams(fields)}),
    });
    const data = await response.json().catch(() => null);
    if (!response.ok || data == null) throw new ConsentError(message(response.status, data?.error));
    return data;
}

const reads = new Map([
    ['lists:write', 'lists:read'],
    ['retainers:register', 'retainers:read'],
    ['retainers:upload', 'retainers:read'],
    ['gil:write', 'gil:read'],
]);
const grouped = scopes => new Set(scopes.map(s => s.startsWith('notifications:') ? 'notifications' : s));

export async function enable({one, all}) {
    if (!one('meta#ultros-plugin-document') || !['/plugin/verify', '/plugin/devices'].includes(location.pathname)) return;
    const root = one('#tc-plugin [data-plugin-controls]');
    const status = one('#tc-plugin-status'), error = one('#tc-plugin-error'), retry = one('#tc-plugin-retry');
    const mode = root.dataset.pluginControls;
    const clone = key => one('#tc-plugin-' + key, root).content.firstElementChild.cloneNode(true);
    const reset = (text = '') => { status.textContent = text; error.textContent = ''; };
    const fail = reason => {
        reset();
        error.textContent = reason instanceof ConsentError ? reason.message : 'Could not reach Ultros. Check your connection and try again.';
        retry.hidden = false;
    };
    // Never resume a stale review after leaving the consent document.
    addEventListener('pageshow', e => { if (e.persisted) location.reload(); });
    try {
        if (mode === 'devices') return await devices();
        if (typeof window.__ULTROS_CAPTURE_PLUGIN_LINK__ !== 'function') throw new ConsentError('Open the connection page again.');
        window.__ULTROS_CAPTURE_PLUGIN_LINK__();
        const captureError = await window.__ULTROS_PLUGIN_LINK_CAPTURE__;
        if (captureError) throw new ConsentError(captureError);
        reset();
        if (mode === 'signin') {
            retry.before(clone('signin'));
            return;
        }
        if (mode === 'verify') await verify();
    } catch (reason) { fail(reason); }

    async function verify() {
        reset(t('loading', 'Checking your account…'));
        const session = await request('browser/approval');
        if (session.has_pending_link) {
            reset(t('loading', 'Opening request…'));
            return review(await request('browser/link/select', {csrf: session.csrf}));
        }
        const form = one('#tc-plugin-select'), input = one('#plugin-code'), button = one('button', form);
        one('#tc-plugin-account').textContent = 'Connecting as ' + session.account_name + '.';
        reset();
        form.addEventListener('submit', async event => {
            event.preventDefault();
            if (button.disabled) return;
            reset(t('loading', 'Opening request…'));
            button.disabled = input.disabled = true;
            try {
                const selection = await request('pairings/select', {csrf: session.csrf, user_code: input.value.trim()});
                input.value = '';
                review(selection);
            } catch (reason) {
                fail(reason);
                button.disabled = input.disabled = false;
                input.focus();
                input.select();
            }
        });
        button.disabled = form.hidden = false;
    }

    function review({account_name, code, label, scopes, csrf, nonce}) {
        reset();
        one('#tc-plugin-select').remove();
        const panel = clone('review');
        const fieldset = one('fieldset', panel), approve = one('[value=approve]', panel), deny = one('[value=deny]', panel);
        one('.tc-plugin-prompt', panel).textContent = 'Connect ' + label + ' to ' + account_name + '?';
        // The selection returns the normalized code. Match the grouping shown in game.
        one('code', panel).textContent = code.replace(/^([A-Z0-9]{4})([A-Z0-9]{4})$/, '$1-$2');
        const requested = grouped(scopes);
        for (const row of all('[data-scope]', one('#tc-plugin-scopes').content)) {
            if (!requested.has(row.dataset.scope)) continue;
            const option = row.cloneNode(true);
            one('input', option).checked = true;
            fieldset.append(option);
        }
        const options = all('input', fieldset);
        const selected = () => options.filter(o => o.checked).map(o => o.value);
        const update = () => {
            const enabled = selected();
            approve.disabled = !enabled.length || fieldset.disabled;
            one('.tc-plugin-upload', panel).hidden = !enabled.includes('retainers:upload');
        };
        fieldset.addEventListener('change', ({target}) => {
            for (const option of options) {
                if (target.checked && option.value === reads.get(target.value)) option.checked = true;
                if (!target.checked && reads.get(option.value) === target.value) option.checked = false;
            }
            update();
        });
        for (const button of [approve, deny]) button.addEventListener('click', async () => {
            if (button.disabled || fieldset.disabled) return;
            const fields = new URLSearchParams({csrf, nonce, decision: button.value});
            if (button === approve) for (const scope of selected()) fields.append('scope', scope);
            fieldset.disabled = approve.disabled = deny.disabled = true;
            reset(t('loading', 'Saving…'));
            try {
                const result = await request('pairings/approve', fields);
                const decision = clone(result.approved ? 'approved' : 'declined');
                reset();
                retry.hidden = true;
                panel.replaceWith(decision);
                announce(decision);
            } catch (reason) {
                fail(reason);
                fieldset.disabled = deny.disabled = false;
                update();
            }
        });
        update();
        retry.hidden = false;
        retry.before(panel);
        announce(panel);
    }

    function announce(panel) {
        const heading = one('h3', panel);
        document.title = heading.textContent + ' • Ultros';
        heading.focus({preventScroll: true});
        heading.scrollIntoView({block: 'start'});
    }

    async function devices() {
        const panel = one('[data-testid=plugin-devices]'), list = one('#tc-plugin-sessions');
        const names = new Map(all('[data-scope]', one('#tc-plugin-scopes').content)
            .map(row => [row.dataset.scope, one('strong', row).textContent]));
        const date = (iso, time) => fmtDate(iso, {
            timeZone: 'UTC', month: 'short', day: 'numeric', year: 'numeric',
            ...(time && {hour: '2-digit', minute: '2-digit', hourCycle: 'h23', timeZoneName: 'short'}),
        });
        let busy = false;
        async function load(fields) {
            if (busy) return;
            busy = true;
            all('button', panel).forEach(button => { button.disabled = true; });
            reset(fields ? t('loading', 'Disconnecting…') : t('loading', 'Loading connected clients…'));
            try {
                if (fields) await request('browser/devices/revoke', fields);
                const data = await request('browser/devices');
                one('#tc-plugin-account').textContent = 'Connections for ' + data.account_name + '.';
                one('#tc-plugin-empty').hidden = data.sessions.length > 0;
                list.replaceChildren(...data.sessions.map(session => {
                    const item = clone('device');
                    item.dataset.device = session.id;
                    one('h3', item).textContent = session.label;
                    one('.tc-plugin-access', item).textContent = [...grouped(session.scopes)]
                        .map(scope => names.get(scope) || 'Unknown permission').join(' · ');
                    one('.tc-plugin-dates', item).textContent = loc() === 'en'
                        ? 'Connected ' + date(session.created_at) + ' · Last used ' + date(session.last_seen_at, true)
                        : date(session.created_at) + ' · ' + date(session.last_seen_at, true);
                    const disconnect = one('button', item);
                    disconnect.setAttribute('aria-label', 'Disconnect client ' + session.label);
                    disconnect.addEventListener('click', () => load({csrf: data.csrf, device: session.id}));
                    return item;
                }));
                panel.hidden = false;
                retry.hidden = true;
                reset(fields ? 'Client disconnected.' : '');
            } catch (reason) {
                panel.hidden = true;
                fail(reason);
            } finally {
                all('button', panel).forEach(button => { button.disabled = false; });
                busy = false;
            }
        }
        one('#tc-plugin-refresh').addEventListener('click', () => load());
        await load();
    }
}
