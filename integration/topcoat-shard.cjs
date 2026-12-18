const assert = require('node:assert/strict');

// Inspect the same Topcoat request and frame boundaries as the browser.
// Private values should occur only in the intended shard's POST arguments.
function args(request, path) {
    if (new URL(request.url()).pathname !== '/market-beta/'+path) return;
    assert.equal(request.method(), 'POST');
    assert.ok(request.headers()['x-topcoat-identity']);
    return JSON.parse(request.postData()).args;
}

async function html(response) {
    assert.match(response.headers()['content-type'], /^application\/x-ndjson/);
    const frames = (await response.text()).trim().split('\n').map(line=>JSON.parse(line));
    assert.equal(frames[0].t,'snapshot');
    return frames.map(frame=>frame.html).join('');
}

module.exports={args,html};
