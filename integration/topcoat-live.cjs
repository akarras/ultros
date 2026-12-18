const shard=require('./topcoat-shard.cjs');
const assert = require('node:assert/strict');

// Exercise real subscriptions and reads against local markets. Replay
// notifications at the browser boundary so no external ingest is required.
module.exports = async function liveItem(tab,visit,world) {
    const key='ultros.market.live.v1';
    const path='/item/'+world+'/5057';
    const saved=await tab.evaluate(key=>{
        const old=localStorage.getItem(key);
        localStorage.removeItem(key);
        return old;
    },key);
    const {identifier}=await tab.evaluateOnNewDocument(()=>{
        const sockets=[];
        window.marketSockets=sockets;
        const Socket=window.WebSocket;
        window.WebSocket=class extends Socket {
            constructor(...args) {
                super(...args);
                this.sent=[];
                if (this.url.endsWith('/api/v1/realtime/events')) sockets.push(this);
            }
            send(data) {
                this.sent.push(JSON.parse(data));
                return super.send(data);
            }
        };
    });
    const updates=[];
    const collect=request=>{
        const mode=shard.args(request,'market-book')?.[1];
        if (mode) updates.push(mode);
    };
    tab.on('request',collect);
    const next=mode=>tab.waitForResponse(r=>shard.args(r.request(),'market-book')?.[1]===mode,{timeout:12000});
    try {
        await visit(path);
        const button = '#tc-live-toggle';
        await tab.waitForSelector(button,{visible:true});
        assert.equal(await tab.evaluate(()=>marketSockets.length),0,'Live prices must be opt-in');
        await tab.evaluate(()=>{
            window.originalHeading=document.querySelector('#overview h1');
            window.originalForm=document.querySelector('.tc-compare');
            window.originalShell=document.querySelector('#ultros-workspace');
        });
        const first=next('recent');
        await tab.click(button);
        await tab.waitForSelector('#tc-live-status.tc-online');
        const initial=await first;
        assert.equal(initial.status(),200);
        assert.match(initial.headers()['cache-control'],/private.*no-store/);
        const recent=await shard.html(initial);
        assert.match(recent,/id="tc-market-series"/);
        assert.doesNotMatch(recent,/<html|<script|adsbygoogle|__ULTROS_BOOTSTRAP__|id="ultros-workspace"|<h1/);
        await tab.waitForFunction(()=>document.querySelector('#tc-live-status').textContent.startsWith('Live · '));
        const subs=await tab.evaluate(()=>marketSockets.at(-1).sent.map(x=>x.AddSubscribe));
        assert.deepEqual(subs.map(s=>s.msg_type),['Listings','Sales']);
        assert.deepEqual(subs[0].filter,subs[1].filter);
        assert.match(JSON.stringify(subs[0].filter),/"Item":5057/);
        const bookRefresh=next('book');
        await tab.evaluate(()=>{
            const stream=marketSockets.at(-1);
            window.originalChart=document.querySelector('#tc-market-series');
            for(let i=0;i<20;i++) {
                stream.dispatchEvent(new MessageEvent('message',{data:JSON.stringify({SubscriptionEvent:{
                    subscription_id:1,event:{Listings:{Updated:{item_id:5057}}}
                }})}));
            }
        });
        const book=await bookRefresh;
        const html=await shard.html(book);
        assert.match(html,/id="tc-market-depth"/);
        assert.match(html,/id="listings"/);
        assert.doesNotMatch(html,/id="tc-market-series"|id="market-history"|<html|<script/);
        assert.ok(html.length<recent.length);
        assert.deepEqual(updates,['recent','book']);
        assert.ok(await tab.evaluate(()=>originalChart.isConnected && originalHeading.isConnected &&
                originalForm.isConnected && originalShell.isConnected));
        await tab.waitForSelector('#tc-runtime');
        const switchView = async selector => {
            const count=await tab.evaluate(()=>marketSockets.length);
            await require('./topcoat-follow.cjs')(tab,selector);
            await tab.waitForSelector('#tc-live-status.tc-online');
            await tab.waitForFunction(i=>marketSockets[i-1].readyState===WebSocket.CLOSED,{},count);
            assert.equal(await tab.evaluate(()=>marketSockets.length),count+1);
            assert.equal(await tab.evaluate(()=>marketSockets.filter(s=>s.readyState===WebSocket.OPEN).length),1);
        };
        await switchView('.tc-quality [data-filter-quality=hq]');
        assert.deepEqual(await tab.evaluate(()=>marketSockets.at(-1).sent.map(x=>x.AddSubscribe)),subs);
        await switchView('#history .tc-compare-worlds');
        assert.notDeepEqual(await tab.evaluate(()=>marketSockets.at(-1).sent[0].AddSubscribe.filter),subs[0].filter);
        await visit(path+'?period=30&view=worlds&need=2');
        await tab.waitForSelector('#tc-live-status.tc-online');
        await tab.focus('input[name=need][type=number]');
        await tab.keyboard.press('End');
        await tab.keyboard.type('3');
        await tab.waitForFunction(()=>document.querySelector('#tc-live-status').textContent.startsWith('Live · '));
        assert.equal(await tab.$eval('input[name=need][type=number]',n=>n.value),'23');
        assert.equal(updates.at(-1),'book','Never refetch a long history for live listings');
        await tab.click(button);
        await tab.waitForFunction(()=>marketSockets.at(-1).readyState===WebSocket.CLOSED);
        assert.equal(await tab.$eval('#tc-live-status',n=>n.textContent),'Paused');
        await visit(path+'?view=basket');
        assert.equal(await tab.$('#tc-watch'),null);
        assert.equal(await tab.evaluate(()=>marketSockets.length),0);
    } finally {
        tab.off('request',collect);
        await tab.removeScriptToEvaluateOnNewDocument(identifier);
        await tab.evaluate((key,saved)=>{
            if(saved==null) localStorage.removeItem(key);
            else localStorage.setItem(key,saved);
        },key,saved);
    }
};
