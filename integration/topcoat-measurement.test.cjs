'use strict';
// The probe is shared by both SSR shells. Check its wire contract and timing
// without a browser, network, analytics identity, or a running experiment.
const assert = require('node:assert/strict');
const { test } = require('node:test');
const { readFileSync } = require('node:fs');
const { join } = require('node:path');
const { runInNewContext } = require('node:vm');
const probe = readFileSync(join(__dirname,'../ultros-frontend/ultros-app/src/item-ready.js'),'utf8');

function start(hidden=false) {
    const sent = [], listeners = {};
    let observer, mutations, timer, result;
    const location = {pathname:'/item/World/5057', search:'?secret=excluded'};
    const sandbox = {
        location,
        performance:{now:()=>100},
        addEventListener:(k,cb)=>{listeners[k]=cb;},
        removeEventListener:k=>delete listeners[k],
        document:{
            hidden,
            addEventListener:(k,cb)=>{listeners[k]=cb;},
            removeEventListener:k=>delete listeners[k],
        },
        MutationObserver:class {
            constructor(cb){mutations=cb;}
            observe(){}
            disconnect(){mutations=null;}
        },
        IntersectionObserver:class {
            constructor(cb){observer=cb;}
            observe(el){assert.equal(el,result);}
            disconnect(){observer=null;}
        },
        setTimeout:cb=>{timer=cb;}, clearTimeout:()=>{timer=null;},
        fetch:(url,request)=>{sent.push({url,request});return Promise.resolve();},
    };
    sandbox.window=sandbox;
    runInNewContext(probe,sandbox);
    return {
        sent, location,
        read(type,time,ratio=1) {
            result={textContent:type==='empty'?'No listings':'424 gil',dataset:{ultrosResult:type},isConnected:true,
                nodeType:1,matches:()=>true,querySelectorAll:()=>[]};
            mutations?.([{target:{},addedNodes:[result]}]);
            assert.ok(mutations,'Keep watching in case hydration replaces the first marker');
            observer?.([{target:result,isIntersecting:true,intersectionRatio:ratio,time}]);
        },
        hide(){listeners.pagehide?.();},
        expire(){timer?.();},
        check(expected){
            assert.equal(sent.length,1);
            const {url,request}=sent[0];
            assert.equal(url,'/market-beta/item-ready');
            assert.equal(request.mode,'same-origin');
            assert.equal(request.credentials,'same-origin');
            assert.equal(request.referrerPolicy,'no-referrer');
            assert.equal(request.method,'POST');
            assert.equal(request.keepalive,true);
            assert.deepEqual(JSON.parse(request.body),expected);
            assert.deepEqual(Object.keys(listeners),[]);
            assert.equal(observer,null);assert.equal(mutations,null);assert.equal(timer,null);
        }
    };
}

test('only the first visible price or verified empty state sends a result, never a URL',()=>{
    for(const result of ['price','empty']) {
        const run=start();
        run.read(result,125,.1);
        assert.equal(run.sent.length,0);
        run.read(result,1999.5);
        run.hide();run.expire();
        run.check({result,ms:2000});
    }
});
test('hidden documents, navigation away and timeouts are separate from a visible result',()=>{
    start(true).check({result:'hidden',ms:100});
    const closed=start();closed.hide();closed.check({result:'hidden',ms:100});
    const slow=start();slow.expire();slow.check({result:'timeout',ms:100});
    const other=start();other.location.pathname='/';other.read('price',2400);other.check({result:'hidden',ms:2400});
});
