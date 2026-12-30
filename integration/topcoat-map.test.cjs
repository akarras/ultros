const assert = require('node:assert/strict');
const {test} = require('node:test');
const {readFileSync} = require('node:fs');

test('NPC map keeps every marker anchored while panning, zooming and resetting', async t => {
    const {enableMap} = await import('data:text/javascript;base64,'+
        readFileSync(require.resolve('../ultros/static/workspace-map.js')).toString('base64'));
    const element = () => Object.assign(new EventTarget(), {
        style:{}, children:[], append(node) { this.children.push(node); },
        after(bar) { this.bar = bar; }, setAttribute(key,value) { this[key] = value; },
    });
    globalThis.document = {createElement:element,documentElement:{lang:'ja'}};
    globalThis.matchMedia = () => ({matches:false});
    t.after(() => { delete globalThis.document; delete globalThis.matchMedia; });
    const image = element(), frame = element();
    frame.dataset = {zoomIn:'拡大',zoomOut:'縮小',reset:'リセット'};
    frame.getBoundingClientRect = () => ({left:0,top:0,width:100,height:100});
    const pins = [{dataset:{x:'50', y:'50'},style:{}}, {dataset:{x:'60', y:'40'},style:{}}];
    frame.querySelector = selector => selector === 'img' ? image : null;
    frame.querySelectorAll = selector => selector === '.tc-pin' ? pins : [];
    enableMap({querySelector:selector => selector === 'figure' ? frame : null});
    const press = key => frame.dispatchEvent(Object.assign(new Event('keydown'), {key}));
    const positions = () => pins.map(({style}) =>
        [style.left,style.top].map(n => Number.parseFloat(n).toFixed(2)));
    const initial = [['50.00','50.00'],['75.00','25.00']];
    const [minus,status,plus,,reset] = frame.bar.children;
    assert.equal(minus['aria-label'],'縮小');
    assert.equal(plus['aria-label'],'拡大');
    assert.equal(reset.textContent,'リセット');
    assert.deepEqual(positions(),initial);
    press('ArrowLeft');
    assert.deepEqual(positions(),[['65.00','50.00'],['90.00','25.00']]);
    press('+');
    assert.deepEqual(positions(),[['72.50','50.00'],['110.00','12.50']]);
    press('0');
    assert.deepEqual(positions(),[['50.00','50.00'],['60.00','40.00']]);
    press('Home');
    assert.deepEqual(positions(),initial);
    const wheel = deltaY => frame.dispatchEvent(Object.assign(new Event('wheel',{cancelable:true}),
        {clientX:75, clientY:25, deltaY}));
    assert.equal(wheel(-1),true);
    assert.equal(status.value,'250%');
    document.activeElement = frame;
    assert.equal(wheel(-1),false);
    assert.equal(status.value,'300%');
    assert.deepEqual(positions(),[['45.00','55.00'],['75.00','25.00']]);
    wheel(1);
    assert.deepEqual(positions(),initial);
    for (let i=0; i<8; i++) press('+');
    assert.equal(status.value,'800%');
    assert.equal(plus.disabled,true);
    for (let i=0; i<50; i++) { press('ArrowLeft'); press('ArrowDown'); }
    assert.deepEqual(positions()[0],['400.00','-300.00']);
    for (let i=0; i<8; i++) press('-');
    assert.equal(status.value,'100%');
    assert.equal(minus.disabled,true);
    assert.deepEqual(positions(),[['50.00','50.00'],['60.00','40.00']]);
});
