"use strict";
const {test}=require("node:test");
const assert=require("node:assert/strict");
const fs=require("node:fs");
const vm=require("node:vm");
const source=fs.readFileSync(require("node:path").join(__dirname,"../ultros-frontend/ultros-app/src/plugin-link-bootstrap.js"),"utf8");
const token=Buffer.alloc(32,17).toString("base64url");

function boot(hash,{ok=true,status=204,fail=false,path="/plugin/verify",state=null,storage=new Map(),send}={}) {
  const calls=[];const events={};
  const location={pathname:path,search:"?lang=en",hash,reload(){calls.push({reload:true});}};
  const window={};
  const document={documentElement:{inert:false}};
  const context={window,location,AbortController,setTimeout,clearTimeout,document,
    sessionStorage:storage&&{getItem:key=>storage.get(key),setItem:(key,value)=>storage.set(key,value),removeItem:key=>storage.delete(key)},
    addEventListener(name,handler){events[name]=handler;},
    history:{state,replaceState(next,_title,url){this.state=next;calls.push({replace:url});location.hash="";}},
    async fetch(url,options){calls.push({url,options});if(fail)throw new Error("network failure");return send?send():{ok,status};}};
  vm.runInNewContext(source,context);
  return {window,location,calls,events,document,history:context.history,storage};
}

test("fragment is erased before the credential is posted, with no credential in HTTP URLs",async()=>{
  const page=boot("#pair="+token);
  assert.equal(page.calls[0].replace,"/plugin/verify?lang=en");
  assert.equal(page.location.hash,"");
  const request=page.calls[1];
  assert.equal(request.url,"/api/v1/plugin/browser/link");
  assert.equal(request.options.method,"POST");
  assert.equal(request.options.credentials,"same-origin");
  assert.equal(request.options.redirect,"error");
  assert.equal(new URLSearchParams(request.options.body).get("token"),token);
  assert.equal(await page.window.__ULTROS_PLUGIN_LINK_CAPTURE__,null);
  assert(!JSON.stringify(page.calls.map(({options,...request})=>request)).includes(token));
});

test("phone entry and unrelated anchors do not capture credentials",()=>{
  for(const hash of ["","#install","#troubleshooting"]){const page=boot(hash);assert.equal(page.calls.length,0);}
  assert.equal(boot("#pair="+token,{path:"/plugin"}).calls.length,0);
});

test("invalid or failed links are cleared and return a safe error",async()=>{
  for(const options of [{ok:false,status:400},{fail:true}]){
    const page=boot("#pair="+token,options);
    const message=await page.window.__ULTROS_PLUGIN_LINK_CAPTURE__;
    assert.equal(page.location.hash,"");
    assert.equal(typeof message,"string");assert(!message.includes(token));
  }
  const malformed=boot("#pair=ABCD-EFGH",{ok:false,status:400});
  assert.equal(new URLSearchParams(malformed.calls[1].options.body).get("token"),"","an invalid fragment still clears an older pending cookie server-side");
  await malformed.window.__ULTROS_PLUGIN_LINK_CAPTURE__;
});

test("opening a fresh link on an existing page waits for capture before reloading",async()=>{
  const page=boot("");page.location.hash="#pair="+token;
  page.events.hashchange();
  assert(!page.calls.some(call=>call.reload));
  await page.window.__ULTROS_PLUGIN_LINK_CAPTURE__;
  await Promise.resolve();
  assert(page.calls.some(call=>call.reload));
  assert.equal(page.location.hash,"");
  const next=boot("",{storage:page.storage,state:page.history.state});
  assert.equal(next.window.__ULTROS_TAKE_PLUGIN_LINK__(),true);
  assert.equal(next.window.__ULTROS_TAKE_PLUGIN_LINK__(),false);
});

test("a failed replacement cannot resume an earlier link on reload or retry",async()=>{
  for(const failure of [{fail:true},{ok:false,status:400},{ok:false,status:429},{ok:true,status:200}]){
    const first=boot("#pair="+token);
    await first.window.__ULTROS_PLUGIN_LINK_CAPTURE__;
    const storage=first.storage;
    assert.equal(storage.size,1);
    assert.match([...storage.values()][0],/^\d+$/);
    const page=boot("",{storage,...failure});
    page.location.hash="#pair="+token;
    page.events.hashchange();
    assert.equal(page.document.documentElement.inert,true);
    assert.equal(storage.size,0);
    const message=await page.window.__ULTROS_PLUGIN_LINK_CAPTURE__;
    assert.equal(typeof message,"string");
    assert.equal(page.calls.filter(c=>c.reload).length,1);
    assert(!JSON.stringify(page.history.state).includes(token));
    const next=boot("",{storage,state:page.history.state});
    assert.equal(await next.window.__ULTROS_PLUGIN_LINK_CAPTURE__,message);
    assert.equal(next.window.__ULTROS_TAKE_PLUGIN_LINK__(),false);
    assert.equal(boot("",{storage}).window.__ULTROS_TAKE_PLUGIN_LINK__(),false);
  }
});

test("a superseded capture cannot reload the document or restore its pending marker",async()=>{
  const responses=[];
  const page=boot("",{send:()=>new Promise(resolve=>responses.push(resolve))});
  const change=()=>{
    page.location.hash="#pair="+token;
    page.events.hashchange();
    return page.window.__ULTROS_PLUGIN_LINK_CAPTURE__;
  };
  const old=change(), newest=change();
  assert.equal(page.calls.find(call=>call.options).options.signal.aborted,true);
  responses[1]({ok:false,status:400});
  await newest;
  responses[0]({ok:true,status:204});
  await old;
  assert.equal(page.calls.filter(c=>c.reload).length,1);
  assert.equal(page.storage.size,0);
  assert.equal(page.history.state.pluginLinkFailure,400);
});

test("blocked session storage permits this document's capture but no implicit continuation",async()=>{
  const page=boot("#pair="+token,{storage:null});
  assert.equal(await page.window.__ULTROS_PLUGIN_LINK_CAPTURE__,null);
  assert.equal(page.window.__ULTROS_TAKE_PLUGIN_LINK__(),true);
  assert.equal(page.window.__ULTROS_TAKE_PLUGIN_LINK__(),false);
  assert.equal(boot("",{storage:null}).window.__ULTROS_TAKE_PLUGIN_LINK__(),false);
});

test("a sign-in continuation expires with the pending link and is consumed once",async()=>{
  const page=boot("#pair="+token);
  await page.window.__ULTROS_PLUGIN_LINK_CAPTURE__;
  const storage=page.storage;
  const [key,until]=[...storage.entries()][0];
  assert(Number(until)>Date.now()&&Number(until)<=Date.now()+300000);
  assert.equal(boot("").window.__ULTROS_TAKE_PLUGIN_LINK__(),false);
  assert.equal(boot("",{storage}).window.__ULTROS_TAKE_PLUGIN_LINK__(),true);
  assert.equal(boot("",{storage}).window.__ULTROS_TAKE_PLUGIN_LINK__(),false);
  storage.set(key,String(Date.now()-1));
  assert.equal(boot("",{storage}).window.__ULTROS_TAKE_PLUGIN_LINK__(),false);
  assert.equal(storage.size,0);
});
