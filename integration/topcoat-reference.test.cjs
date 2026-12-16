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
