// Loaded on server-only documents with an AdSense preload. Slots, client,
// sizes and responsive visibility remain owned by the shared Ad components.
const i18n = () => globalThis.__ultrosI18n;
const t = (key, fallback, vars) => (i18n()?.t && i18n().locale?.() !== 'en') ? i18n().t(key, vars, fallback) : fallback;
let loader;
const unfilled = new WeakSet();

export function ads(signal) {
    const preload = document.querySelector('link[rel=preload][href*="adsbygoogle"]');
    const units = [...document.querySelectorAll('ins.adsbygoogle[data-ad-slot]')];
    const anchor = document.querySelector('.app-bottom-anchor-ad');
    const dismissKey = 'ultros_anchor_ad_dismissed';
    const blockedKey = 'ultros_adblock_notice_dismissed';

    function track(event, placement, slot) {
        window.gtag?.('event', event, {
            ad_placement: placement,
            ad_slot: slot,
            viewport_bucket: innerWidth < 1024 ? 'mobile' : innerWidth < 1536 ? 'laptop' : 'wide'
        });
    }
    function dismiss() {
        anchor?.remove();
        try { sessionStorage.setItem(dismissKey, '1'); } catch { /* session only */ }
    }
    try { if (sessionStorage.getItem(dismissKey) === '1') anchor?.remove(); } catch { /* storage unavailable */ }
    anchor?.querySelector('.app-bottom-anchor-dismiss')?.addEventListener('click', dismiss, {signal});

    for (const badge of document.querySelectorAll('.ad-badge-trigger')) {
        badge.addEventListener('click', () => {
            const open = badge.parentNode.querySelector('.ad-disclaimer-popover');
            badge.setAttribute('aria-expanded', String(!open));
            if (open) { open.remove(); return; }
            const note = document.createElement('div');
            note.className = 'ad-disclaimer-popover';
            note.textContent = 'Ads support Ultros. You can disable them anytime in ';
            const settings = document.createElement('a');
            settings.href = '/settings#ads';
            settings.className = 'ad-disclaimer-link';
            settings.textContent = 'Settings';
            note.append(settings);
            badge.parentNode.append(note);
        }, {signal});
        badge.addEventListener('keydown', e => {
            if (e.key === 'Escape' && badge.getAttribute('aria-expanded') === 'true') badge.click();
        }, {signal});
    }

    function blocked() {
        for (const unit of units) unit.closest('.ad')?.classList.add('hidden');
        if (!navigator.onLine) return;
        track('ad_blocked','loader','none');
        try { if (localStorage.getItem(blockedKey)) return; } catch { /* optional */ }
        const notice = document.createElement('aside');
        notice.className = 'ad-block-notice tc-ad-notice';
        notice.setAttribute('aria-label', 'Ad preferences');
        const close = document.createElement('button');
        close.textContent = t('close', 'Dismiss');
        close.className = 'btn-ghost ad-block-notice-btn';
        close.addEventListener('click', () => {
            notice.remove();
            try { localStorage.setItem(blockedKey,'1'); } catch { /* optional */ }
        }, {signal});
        const settings = document.createElement('a');
        settings.href = '/settings#ads';
        settings.textContent = 'Ads support Ultros. ';
        const action = document.createElement('span');
        action.textContent = 'Turn ads off in Settings';
        settings.append(action);
        notice.append(settings, close);
        document.body.append(notice);
        try {
            if (sessionStorage.getItem('ultros_adblock_notice_shown')) return;
            sessionStorage.setItem('ultros_adblock_notice_shown','1');
        } catch { /* optional */ }
        track('ad_block_notice_shown','notice','none');
    }

    const near = new Set();
    const sent = new WeakSet();
    const size = new ResizeObserver(entries => entries.forEach(e => request(e.target)));
    const observer = new IntersectionObserver(entries => {
        for (const entry of entries) {
            if (entry.isIntersecting) {
                near.add(entry.target);
                request(entry.target);
            } else near.delete(entry.target);
        }
    }, {rootMargin:'300px'});
    function request(unit) {
        if (signal.aborted || !near.has(unit) || sent.has(unit) || !unit.isConnected || !unit.offsetWidth) return;
        sent.add(unit);
        observer.unobserve(unit);
        size.unobserve(unit);
        near.delete(unit);
        if (!loader) {
            loader = document.createElement('script');
            loader.id = 'ultros-adsbygoogle-loader';
            loader.async = true;
            loader.crossOrigin = 'anonymous';
            loader.src = preload.href;
            loader.addEventListener('error', () => { loader.dataset.failed='true'; }, {once:true});
        }
        // A document morph removes dynamically appended scripts. Reattaching
        // the same element keeps the loader from executing a second time.
        if (!loader.isConnected) document.head.append(loader);
        const wrapper = unit.closest('.ad');
        const status = new MutationObserver(() => {
            const value = unit.dataset.adStatus;
            if (!['filled','unfilled'].includes(value)) return;
            status.disconnect();
            if (value === 'unfilled') { unfilled.add(unit); wrapper.classList.add('hidden'); }
            track('ad_' + value, wrapper.dataset.placement, unit.dataset.adSlot);
        });
        signal.addEventListener('abort',()=>status.disconnect(),{once:true});
        status.observe(unit, {attributes:true, attributeFilter:['data-ad-status']});
        try { (window.adsbygoogle ||= []).push({}); }
        catch { status.disconnect(); wrapper.classList.add('hidden'); }
    }
    if (loader?.dataset.failed) { blocked(); return; }
    window.addEventListener('error',event=>{
        if (event.target===loader) blocked();
    },{capture:true,signal});
    for (const unit of units) {
        if (unfilled.has(unit)) {unit.closest('.ad')?.classList.add('hidden');continue;}
        if (!unit.isConnected || unit.hasAttribute('data-adsbygoogle-status')) continue;
        observer.observe(unit);
        size.observe(unit);
    }
    signal.addEventListener('abort', () => {
        observer.disconnect();
        size.disconnect();
    }, {once:true});
}
