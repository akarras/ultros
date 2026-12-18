// The SVG and all readings work without this optional pointer and keyboard layer.
export function exploreChart(one, all, root = document, signal) {
    const plot = one('.tc-plot',root);
    if (!plot || plot.getAttribute('role') === 'slider') return;
    const readings = all('.tc-chart-table li',root);
    const explicit = readings[0]?.hasAttribute('data-x');
    // The visible geometry is also the data source. A point may occur on
    // either line or both, and an isolated point uses two equal endpoints.
    function marker(alternate) {
        const dot = document.createElementNS('http://www.w3.org/2000/svg','circle');
        dot.setAttribute('r','5');
        dot.setAttribute('class','tc-focus' + (alternate ? ' tc-alt' : ''));
        return dot;
    }
    const series = all('g.tc-primary, g.tc-peer', plot).map(group => {
        const points = new Map();
        for (const line of all('polyline', group)) {
            for (const {x,y} of line.points) points.set(x,y);
        }
        return {points, dot:marker(group.matches('.tc-peer'))};
    });
    // Multi-character balance series may have simultaneous samples or
    // round to the same SVG coordinate. Keep every reading addressable.
    const positions = explicit ? readings.map(node=>Number(node.dataset.x)) :
        [...new Set(series.flatMap(({points})=>[...points.keys()]))].sort((a,b)=>a-b);
    const output = one('#tc-point, .tc-reading',root);
    const cursor = explicit ? marker(false) : null;
    if (!positions.length || readings.length !== positions.length || !output) return;
    const rule = document.createElementNS('http://www.w3.org/2000/svg','line');
    rule.setAttribute('y2',plot.viewBox.baseVal.height);
    rule.setAttribute('class','tc-cursor');
    plot.append(rule, ...series.map(s => s.dot));
    if (cursor) plot.append(cursor);
    plot.setAttribute('role','slider');
    plot.setAttribute('tabindex','0');
    plot.setAttribute('aria-label',plot.getAttribute('aria-label') + ' Use the arrow keys to inspect observations.');
    plot.setAttribute('aria-valuemin','1');
    plot.setAttribute('aria-valuemax', String(positions.length));
    let index = positions.length - 1;
    const select = next => {
        index = Math.max(0, Math.min(positions.length - 1, next));
        const x = positions[index];
        const label = readings[index].textContent;
        if (cursor) {
            cursor.setAttribute('cx',x);
            cursor.setAttribute('cy',readings[index].dataset.y);
        }
        for (const {dot, points} of series) {
            dot.setAttribute('visibility', points.has(x) ? 'visible' : 'hidden');
            if (points.has(x)) {
                dot.setAttribute('cx', x);
                dot.setAttribute('cy', points.get(x));
            }
        }
        rule.setAttribute('x1',x);
        rule.setAttribute('x2',x);
        output.textContent = label;
        plot.setAttribute('aria-valuenow',String(index + 1));
        plot.setAttribute('aria-valuetext',label);
    };
    let cachedBounds = null;
    let raf = 0;
    let lastClientX = 0;
    const clearBounds = () => { cachedBounds = null; };
    window.addEventListener('resize', clearBounds, {signal, passive:true});
    window.addEventListener('scroll', clearBounds, {signal, passive:true});
    const inspectX = clientX => {
        const bounds = cachedBounds || (cachedBounds = plot.getBoundingClientRect());
        if (!bounds.width) return;
        const x = (clientX - bounds.left) * plot.viewBox.baseVal.width / bounds.width;
        // Sales and history buckets are sorted by time. Find the nearest
        // observation without scanning the whole series on each pointer move.
        let lo = 0, hi = positions.length - 1;
        while (lo < hi) {
            const mid = (lo + hi) >>> 1;
            if (positions[mid] < x) lo = mid + 1;
            else hi = mid;
        }
        const next = lo > 0 && x - positions[lo-1] <= positions[lo] - x ? lo-1 : lo;
        if (next !== index) select(next);
    };
    plot.addEventListener('pointerenter', () => { cachedBounds = plot.getBoundingClientRect(); }, {signal});
    plot.addEventListener('pointerdown', event => {
        cachedBounds = plot.getBoundingClientRect();
        inspectX(event.clientX);
    }, {signal});
    plot.addEventListener('pointermove', event => {
        lastClientX = event.clientX;
        if (raf) return;
        raf = requestAnimationFrame(() => {
            raf = 0;
            inspectX(lastClientX);
        });
    }, {signal});
    plot.addEventListener('keydown', event => {
        const keys = {ArrowLeft:index-1, ArrowRight:index+1, ArrowDown:index-1, ArrowUp:index+1,
            Home:0, End:positions.length-1, PageUp:index+10, PageDown:index-10};
        if (!Object.hasOwn(keys,event.key)) return;
        event.preventDefault();
        select(keys[event.key]);
    }, {signal});
    select(index);
}
