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
const t = (key, fallback, vars) => i18n()?.t?.(key, vars, '') || fallback;

// A fast approval response may beat the locale preload. Update only the
// original text, without holding up link capture or repeating any requests.
function translated(node, key, fallback, vars) {
    node.textContent = t(key, fallback, vars);
    if (loc() !== 'en' && !i18n()?.ready?.()) {
        document.addEventListener('ultros:translations', () => {
            if (node.isConnected && node.textContent === fallback) node.textContent = t(key, fallback, vars);
        }, {once:true});
    }
}

class ConsentError extends Error {
    constructor(key, fallback) {
        super(fallback);
        this.key = key;
    }
}
class InvalidLinkError extends ConsentError {}

function requestError(status, code) {
    if (status === 401) return new ConsentError('plugin_session_expired', 'Your sign-in has expired. Sign in again, then start a new connection.');
    if (status === 429) return new ConsentError('plugin_rate_limit', 'Too many attempts. Wait a few minutes before trying again.');
    if (code === 'invalid_or_expired_code') return new ConsentError('plugin_invalid_code', 'That code is incorrect or has expired. Check the code in your game, or start a new connection there.');
    if (status === 403 || code === 'expired_token') return new ConsentError('plugin_expired_request', 'This connection request has expired or your account changed. Start again and compare the code in your game.');
    if (code === 'invalid_approved_scopes') return new ConsentError('plugin_invalid_scopes', 'Choose at least one permission. Changes to lists, retainers or gil require the matching read permission.');
    return new ConsentError('plugin_retry_request', 'The request could not be completed. Start again to retry.');
}

// The shared pre-startup script resolves with one of three public messages.
function linkError(text) {
    const key = text.startsWith('Too many link attempts') ? 'plugin_rate_limit' :
        text.startsWith('This connection link is invalid') ? 'plugin_invalid_link' : 'plugin_link_failed';
    return new ConsentError(key, text);
}

async function request(path, fields) {
    const response = await fetch('/api/v1/plugin/' + path, {
        method: fields ? 'POST' : 'GET', credentials: 'same-origin', cache: 'no-store', redirect: 'error',
        ...(fields && {body: new URLSearchParams(fields)}),
    });
    const data = await response.json().catch(() => null);
    if (response.status === 400 && data?.error === 'invalid_or_expired_link') {
        throw new InvalidLinkError('plugin_invalid_link', 'This connection link is invalid or has expired. Start a new connection in game, or enter its short code.');
    }
    if (!response.ok || data == null) throw requestError(response.status, data?.error);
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
    if (!root) return;
    const status = one('#tc-plugin-status'), error = one('#tc-plugin-error'), retry = one('#tc-plugin-retry');
    const mode = root.dataset.pluginControls;
    const clone = key => one('#tc-plugin-' + key, root).content.firstElementChild.cloneNode(true);
    const reset = (key, fallback) => {
        if (key) translated(status, key, fallback);
        else status.textContent = '';
        error.textContent = '';
    };
    const fail = reason => {
        reset();
        if (reason instanceof ConsentError) translated(error, reason.key, reason.message);
        else translated(error, 'plugin_unreachable', 'Could not reach Ultros. Check your connection and try again.');
        retry.hidden = false;
    };
    // Never resume a stale review after leaving the consent document.
    addEventListener('pageshow', e => { if (e.persisted) location.reload(); });
    try {
        if (mode === 'devices') return await devices();
        if (typeof window.__ULTROS_CAPTURE_PLUGIN_LINK__ !== 'function') throw new ConsentError('plugin_link_failed', 'Open the connection page again.');
        window.__ULTROS_CAPTURE_PLUGIN_LINK__();
        const captureError = await window.__ULTROS_PLUGIN_LINK_CAPTURE__;
        if (mode === 'signin') {
            if (captureError) throw linkError(captureError);
            reset();
            retry.before(clone('signin'));
            return;
        }
        if (mode === 'verify') await verify(captureError);
    } catch (reason) { fail(reason); }

    async function verify(captureError) {
        const captured = !captureError && window.__ULTROS_TAKE_PLUGIN_LINK__?.();
        reset('plugin_checking_account', 'Checking your account…');
        const session = await request('browser/approval');
        reset();
        if (captureError) {
            // A failed capture may have left an older pending cookie. Never select it.
            fail(linkError(captureError));
        } else if (captured && session.has_pending_link) {
            reset('plugin_opening_request', 'Opening request…');
            try {
                return review(await request('browser/link/select', {csrf: session.csrf}));
            } catch (reason) {
                // Only an invalid link leaves this approval usable for manual selection.
                if (!(reason instanceof InvalidLinkError)) throw reason;
                fail(reason);
            }
        }
        const form = one('#tc-plugin-select'), input = one('#plugin-code'), button = one('button', form);
        translated(one('#tc-plugin-account'), 'plugin_connecting_as', 'Connecting as ' + session.account_name + '.', {name: session.account_name});
        form.addEventListener('submit', async event => {
            event.preventDefault();
            if (button.disabled) return;
            reset('plugin_opening_request', 'Opening request…');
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
        translated(one('.tc-plugin-prompt', panel), 'plugin_review_prompt', 'Connect ' + label + ' to ' + account_name + '?', {label, account: account_name});
        // The selection returns the normalized code. Match the grouping shown in game.
        one('code', panel).textContent = code.replace(/^([A-Z0-9]{4})([A-Z0-9]{4})$/, '$1-$2');
        const requested = grouped(scopes);
        const groups = [];
        for (const source of all('[data-group]', one('#tc-plugin-scopes').content)) {
            const group = source.cloneNode(true), rows = all('[data-scope]', group);
            const wanted = rows.filter(row => requested.has(row.dataset.scope));
            wanted.forEach(row => { one('input', row).checked = true; });
            // A group describes all of its permissions. For fewer, name only what is asked for.
            if (wanted.length < rows.length) { fieldset.append(...wanted); continue; }
            fieldset.append(group);
            const whole = one('[data-all]', group);
            if (whole) groups.push({whole, options: rows.map(row => one('input', row))});
        }
        const options = all('[name=scope]', fieldset);
        const selected = () => options.filter(o => o.checked).map(o => o.value);
        const update = () => {
            const enabled = selected();
            for (const {whole, options} of groups) {
                const on = options.filter(o => o.checked).length;
                whole.checked = on > 0;
                whole.indeterminate = on > 0 && on < options.length;
            }
            approve.disabled = !enabled.length || fieldset.disabled;
            one('.tc-plugin-upload', panel).hidden = !enabled.includes('retainers:upload');
        };
        fieldset.addEventListener('change', ({target}) => {
            const group = groups.find(g => g.whole === target);
            if (group) group.options.forEach(option => { option.checked = target.checked; });
            else for (const option of options) {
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
            reset('plugin_saving', 'Saving…');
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
        const groups = all('[data-group]', one('#tc-plugin-scopes').content).map(group => ({
            name: one('strong', group).textContent,
            scopes: all('[data-scope]', group).map(row => [row.dataset.scope, one('strong', row).textContent]),
        }));
        const known = new Set(groups.flatMap(({scopes}) => scopes.map(([scope]) => scope)));
        // A whole group reads as one word. Part of a group lists exactly what is allowed.
        const access = granted => [
            ...groups.flatMap(({name, scopes}) => {
                const on = scopes.filter(([scope]) => granted.has(scope));
                return on.length && on.length === scopes.length ? [name] : on.map(([, label]) => label);
            }),
            ...[...granted].filter(scope => !known.has(scope)).map(() => t('plugin_scope_unknown_label', 'Unknown permission')),
        ].join(' · ');
        const date = (iso, time) => fmtDate(iso, {
            timeZone: 'UTC', month: 'short', day: 'numeric', year: 'numeric',
            ...(time && {hour: '2-digit', minute: '2-digit', hourCycle: 'h23', timeZoneName: 'short'}),
        });
        let busy = false;
        async function load(fields) {
            if (busy) return;
            busy = true;
            all('button', panel).forEach(button => { button.disabled = true; });
            if (fields) reset('plugin_disconnecting', 'Disconnecting…');
            else reset('plugin_devices_loading', 'Loading connected clients…');
            try {
                if (fields) await request('browser/devices/revoke', fields);
                const data = await request('browser/devices');
                translated(one('#tc-plugin-account'), 'plugin_devices_for', 'Connections for ' + data.account_name + '.', {name: data.account_name});
                one('#tc-plugin-empty').hidden = data.sessions.length > 0;
                list.replaceChildren(...data.sessions.map(session => {
                    const item = clone('device');
                    item.dataset.device = session.id;
                    one('h3', item).textContent = session.label;
                    one('.tc-plugin-access', item).textContent = access(grouped(session.scopes));
                    const created = date(session.created_at), last_seen = date(session.last_seen_at, true);
                    translated(one('.tc-plugin-dates', item), 'plugin_devices_meta', 'Connected ' + created + ' · Last used ' + last_seen, {created, last_seen});
                    const disconnect = one('button', item);
                    disconnect.setAttribute('aria-label', (disconnect.textContent.trim() || t('plugin_devices_disconnect', 'Disconnect client')) + ' ' + session.label);
                    disconnect.addEventListener('click', () => load({csrf: data.csrf, device: session.id}));
                    return item;
                }));
                panel.hidden = false;
                retry.hidden = true;
                if (fields) reset('plugin_devices_disconnected', 'Client disconnected.');
                else reset();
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
