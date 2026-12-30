// All distances are fractions of the viewport. A resize needs no measurements
// and the destination stays the same size at every zoom level.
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

export function enableMap(box) {
    const frame = box.querySelector('figure');
    const image = frame.querySelector('img');
    const {zoomIn='Zoom in', zoomOut='Zoom out', reset:resetLabel='Find pin'} = frame.dataset;
    const english = loc() === 'en';
    const pins = Array.from(frame.querySelectorAll('.tc-pin'), pin => ({
        pin, px: Number(pin.dataset.x) / 100, py: Number(pin.dataset.y) / 100,
    }));
    const bar = document.createElement('div');
    bar.className = 'tc-map-bar';
    const status = document.createElement('output');
    status.setAttribute('aria-label', english ? 'Map zoom' : zoomIn + ' / ' + zoomOut);
    const button = (label, action, description) => {
        const b = document.createElement('button');
        b.type = 'button';
        b.textContent = label;
        if (description) b.setAttribute('aria-label',description);
        b.addEventListener('click',action);
        bar.append(b);
        return b;
    };
    const help = document.createElement('p');
    help.textContent = !english ? '+ ' + zoomIn + ' · − ' + zoomOut + ' · Home ' + resetLabel
        : matchMedia('(pointer: coarse)').matches
        ? 'Drag to move, pinch to zoom or tap to center.'
        : 'Drag or use arrow keys to move. Click to center. Use + and − to zoom.';
    let x = 0, y = 0, zoom = 1;
    const bounded = value => Math.min(8, Math.max(1, value));
    function render(left, top, scale) {
        zoom = scale;
        x = Math.max(1 - zoom, Math.min(left, 0));
        y = Math.max(1 - zoom, Math.min(top, 0));
        image.style.transform = 'translate(' + x*100 + '%, ' + y*100 + '%) scale(' + zoom + ')';
        for (const {pin,px,py} of pins) {
            pin.style.left = (x + px * zoom)*100 + '%';
            pin.style.top = (y + py * zoom)*100 + '%';
        }
        const label = fmtNum(zoom,{style:'percent'});
        if (status.value !== label) status.value = label;
        minus.disabled = zoom <= 1;
        plus.disabled = zoom >= 8;
    }
    function change(scale, fromX=.5, fromY=.5, toX=fromX, toY=fromY) {
        const next = bounded(scale);
        render(toX - (fromX-x)*next/zoom, toY - (fromY-y)*next/zoom, next);
    }
    const reset = () => render(.5 - 2.5*pins[0].px, .5 - 2.5*pins[0].py, 2.5);
    const fit = () => render(0,0,1);
    const minus = button('−', () => change(zoom/1.5), zoomOut);
    bar.append(status);
    const plus = button('+', () => change(zoom*1.5), zoomIn);
    button(english ? 'Fit' : fmtNum(1,{style:'percent'}), fit);
    button(english ? 'Find pin' : resetLabel, reset);
    frame.after(bar,help);
    reset();
    frame.tabIndex = 0;
    frame.setAttribute('aria-label',(english ? 'Interactive map' : image.alt) + '. ' + help.textContent);
    frame.addEventListener('keydown',event=>{
        if (event.altKey || event.ctrlKey || event.metaKey) return;
        switch(event.key) {
            case '+': case '=': change(zoom*1.5); break;
            case '-': change(zoom/1.5); break;
            case 'ArrowLeft': render(x+.15,y,zoom); break;
            case 'ArrowRight': render(x-.15,y,zoom); break;
            case 'ArrowUp': render(x,y+.15,zoom); break;
            case 'ArrowDown': render(x,y-.15,zoom); break;
            case 'Home': reset(); break;
            case '0': fit(); break;
            default: return;
        }
        event.preventDefault();
    });
    const local = event => {
        const rect = frame.getBoundingClientRect();
        return [(event.clientX-rect.left)/rect.width,(event.clientY-rect.top)/rect.height];
    };
    frame.addEventListener('wheel',event=>{
        // Only take the wheel after deliberate focus, preserving browser zoom.
        if (document.activeElement!==frame || event.metaKey || event.ctrlKey || !event.deltaY) return;
        const scale=bounded(event.deltaY<0 ? zoom*1.2 : zoom/1.2);
        if (scale===zoom) return;
        event.preventDefault();
        change(scale,...local(event));
    },{passive:false});
    const pointers = new Map();
    let tap;
    frame.addEventListener('pointerdown',event=>{
        if (event.button!==0 || pointers.size>=2) return;
        frame.setPointerCapture(event.pointerId);
        const point=local(event);
        tap = pointers.size ? null : point;
        pointers.set(event.pointerId,point);
    });
    const distance = (a,b) => Math.hypot(a[0]-b[0],a[1]-b[1]);
    frame.addEventListener('pointermove',event=>{
        const prev=pointers.get(event.pointerId);
        if (!prev) return;
        const next=local(event);
        if (tap && distance(next,tap)<.01) return;
        tap=null;
        pointers.set(event.pointerId,next);
        if (pointers.size===1) {
            render(x + next[0]-prev[0], y + next[1]-prev[1], zoom);
        } else {
            const [a,b]=pointers.values();
            const other=a===next?b:a;
            const factor=distance(next,other)/Math.max(.001,distance(prev,other));
            // Scale about the other finger so either finger can move.
            change(zoom*factor,...other);
        }
    });
    frame.addEventListener('pointerup',event=>{
        if (pointers.delete(event.pointerId) && tap) {
            change(zoom===1?2.5:zoom,...tap,.5,.5);
            tap=null;
        }
    });
    for (const kind of ['pointercancel','lostpointercapture']) {
        frame.addEventListener(kind,event=>{ if (pointers.delete(event.pointerId)) tap=null; });
    }
    const failed=()=>{
        help.textContent=t('error', 'Map image unavailable. The coordinates above still work in game.');
        bar.remove();
        frame.hidden=true;
    };
    image.addEventListener('error',failed,{once:true});
    if (image.complete && !image.naturalWidth) failed();
}
