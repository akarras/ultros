const assert = require('node:assert/strict');
const {test} = require('node:test');
const {readFileSync} = require('node:fs');
const {join} = require('node:path');

const modulePromise = import('data:text/javascript;base64,'+
    readFileSync(join(__dirname,'../ultros/static/workspace-reference.js')).toString('base64'));

test('reference runner encodes each path component and query independently', async () => {
    const {requestPath,example} = await modulePromise;
    const pathField = (param,value) => ({dataset:{in:'path',param},value});
    const queryField = (param,value) => ({dataset:{in:'query',param},value});
    assert.equal(requestPath('/api/v1/bulkListings/{world}/{itemids}',[
        pathField('world','North-America'),pathField('itemids','5057,42'),
        queryField('q','two words + #?'),queryField('format','')
    ]),'/api/v1/bulkListings/North-America/5057,42?q=two+words+%2B+%23%3F');
    for (const raw of ['','.', '..']) {
        assert.throws(()=>requestPath('/api/v1/listings/{world}',[pathField('world',raw)]));
    }
    assert.equal(requestPath('/api/v1/x/{value}',[pathField('value','a\\b/c?d#e%F')]),'/api/v1/x/a%5Cb%2Fc%3Fd%23e%25F');
    for (const bad of ['//example.org', '/api/v1/../other', '/api/v1/{query}', '/api/private']) {
        assert.throws(()=>requestPath(bad,[]));
    }
    const largeId = '{"user":800000000000001123}';
    assert.ok(example('/api/v1/x','POST',largeId).includes(largeId));
    assert.equal(example("/api/v1/x/o'hare",'GET'),"curl -s '/api/v1/x/o'\\''hare'");
});

test('search requires non-blank text but ignores blank optional parameters', async () => {
    const {requestPath} = await modulePromise;
    const search = value => requestPath('/api/v1/search', [
        {dataset:{in:'query', param:'q'}, value, required:true},
        {dataset:{in:'query', param:'lang'}, value:'   ', required:false},
    ]);
    for (const raw of ['', '   ', '\t\u3000']) assert.throws(() => search(raw), /valid q/);
    assert.equal(search('  Iron Ore  '), '/api/v1/search?q=Iron+Ore');
});

test('copy response preserves full JSON even beyond both UTF-8 preview limits', async t => {
    const {enable} = await modulePromise;
    const node = (dataset = {}) => ({
        dataset, hidden:true, textContent:'', setAttribute() {},
        addEventListener(event, handler) { this[event] = handler; },
    });
    const base = 'https://ultros.invalid', template = '/api/v1/changelog';
    const form = node({base, template, method:'GET', showLess:'Réduire', truncated:'{shown} sur {total}'});
    const copy = node({copyCode:'tc-payload'}), example = node({copyCode:'tc-command'});
    const preview = node(), expand = node(), command = node(), status = node();
    const nodes = {
        '#tc-command code':command, '#tc-payload code':preview, '#tc-copy-status':node(),
        '#tc-result-status':status, '#tc-result':node(), '[data-expand]':expand, 'button[type=submit]':node(),
    };
    form.querySelector = selector => nodes[selector];
    form.querySelectorAll = selector => selector === '[data-copy-code]' ? [example,copy] : [];
    const writes = [];
    const clipboard = {writeText:async value => writes.push(value)};
    for (const [key,value] of Object.entries({navigator:{clipboard}, location:new URL(base)})) {
        const old = Object.getOwnPropertyDescriptor(globalThis,key);
        Object.defineProperty(globalThis,key,{configurable:true,value});
        t.after(() => old ? Object.defineProperty(globalThis,key,old) : delete globalThis[key]);
    }
    t.mock.method(globalThis,'setTimeout',(fn,ms) => { if (ms === 2000) fn(); });
    let body = '{"id":800000000000001123,"text":"' + 'x'.repeat(25*1024) + '"}';
    const fetchMock = t.mock.method(globalThis,'fetch',async () => new Response(body));
    enable(form);
    const submit = () => form.submit({preventDefault() {}});
    await submit();
    assert.match(preview.textContent,/…$/);
    assert.equal(copy.hidden,false);
    await copy.click();
    expand.click();
    assert.equal(preview.textContent,body);
    assert.equal(expand.textContent,'Réduire');
    await copy.click();
    await example.click();
    assert.deepEqual(writes,[body,body,"curl -s 'https://ultros.invalid/api/v1/changelog'"]);
    body = JSON.stringify('獲'.repeat(90*1024));
    await submit();
    assert.match(status.textContent,/24 KiB sur /);
    assert.equal(preview.textContent,'"'+ '獲'.repeat(8191)+'\n…');
    assert.equal(copy.hidden,false);
    await copy.click();
    assert.equal(writes.at(-1),body);
    expand.click();
    assert.match(status.textContent,/256 KiB sur /);
    assert.equal(preview.textContent,'"'+ '獲'.repeat(87381));
    assert.equal(copy.hidden,false);
    t.after(() => { delete globalThis.ClipboardItem; });
    globalThis.ClipboardItem = class { constructor(data) { this.data = data; } };
    clipboard.write = async ([item]) => writes.push(await item.data['text/plain'].text());
    await copy.click();
    assert.equal(writes.at(-1),body);
    assert.equal(fetchMock.mock.callCount(),2);
    form.input();
    assert.equal(copy.hidden,true);
    body = '[]';
    await submit();
    assert.equal(copy.hidden,false);
    await copy.click();
    assert.equal(writes.at(-1),body);
    const post = node({base, template:'/api/v1/sparklines/Gilgamesh', method:'POST'});
    post.querySelectorAll = () => [];
    post.querySelector = selector => selector === 'textarea' ? {value:' 　',required:true} : nodes[selector];
    enable(post);
    await post.submit({preventDefault() {}});
    assert.match(status.textContent,/valid JSON/);
    assert.equal(fetchMock.mock.callCount(),3);
});

test('response preview stops reading at 256 KiB, preserves UTF-8 and releases streams', async () => {
    const {boundedResponse} = await modulePromise;
    const limit=256*1024;
    const bytes = new TextEncoder().encode('獲得');
    const response = new Response(new ReadableStream({
        start(c) {
            c.enqueue(bytes.subarray(0,2));
            c.enqueue(bytes.subarray(2));
            c.close();
        }
    }));
    assert.deepEqual(await boundedResponse(response),{text:'獲得',size:6,truncated:false});
    assert.equal(response.body.locked,false);
    assert.equal((await boundedResponse(new Response('x'.repeat(limit)))).truncated,false);
    let cancelled=false;
    const big = new Response(new ReadableStream({
        start(c) {
            c.enqueue(new TextEncoder().encode('x'.repeat(limit-1)));
            c.enqueue(bytes);
        },
        cancel(){cancelled=true;}
    }));
    const preview = await boundedResponse(big);
    assert.equal(preview.text,'x'.repeat(limit-1));
    assert.equal(preview.size,limit);
    assert.equal(preview.truncated,true);
    assert.equal(cancelled,true);
    assert.equal(big.body.locked,false);
    assert.deepEqual(await boundedResponse(new Response(null)),{text:'',truncated:false,size:0});
});
