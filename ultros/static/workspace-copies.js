// The classic editor also keeps *synced* lists in localStorage. Verify that
// the server has every operation without ever sending a snapshot, a hash or
// a client version to the network. The device codec is only needed once per
// (browser tab, account, list, local bytes, server version).
const chunk=64;
async function versions(viewer,ids){
    const response=await fetch('/market-beta/list/versions',{
        method:'POST',cache:'no-store',redirect:'error',
        headers:{'Content-Type':'application/json','X-Ultros-Viewer':viewer},
        body:JSON.stringify(ids.map(Number))
    });
    if(!response.ok) throw Error();
    return response.json();
}

async function fingerprint(entry){
    try{
        const bytes=new TextEncoder().encode([entry.key,entry.version,entry.copy].join('\n'));
        const hash=new Uint8Array(await crypto.subtle.digest('SHA-256',bytes));
        return btoa(String.fromCharCode(...hash));
    }catch{return null;}
}

function inspect(bundle,entries){
    return new Promise((resolve,reject)=>{
        const worker=new Worker(import.meta.url,{type:'module'});
        const finish=(fn,value)=>{
            clearTimeout(timer);
            worker.terminate();
            fn(value);
        };
        const timer=setTimeout(()=>finish(reject),15000);
        worker.onerror=event=>{event.preventDefault();finish(reject);};
        worker.onmessageerror=()=>finish(reject);
        worker.onmessage=({data})=>finish(resolve,data);
        worker.postMessage({bundle,entries});
    });
}

export async function verify({viewer,bundle,ids,doc,verified}){
    const entries=[];
    for(let start=0;start<ids.length;start+=chunk){
        const copies=new Map();
        for(const id of ids.slice(start,start+chunk)){
            const key=viewer+'.'+id;
            if(localStorage.getItem('ultros.listdoc.write-paused.v1.'+key)==='1')continue;
            const copy=localStorage.getItem('ultros.listdoc.v1.'+key);
            if(copy && copy.length>=16 && copy.length%4===0)copies.set(id,copy);
        }
        if(!copies.size)continue;
        const online=doc===undefined ? await versions(viewer,[...copies.keys()]) : {[ids[0]]:doc};
        for(const [id,copy] of copies){
            const version=online[id];
            if(!version)continue;
            const entry={id,copy,version,key:'ultros.workspace.synced.v1.'+viewer+'.'+id};
            entry.digest=await fingerprint(entry);
            let cached;
            try{cached=sessionStorage.getItem(entry.key);}catch{ /* Storage is optional. */ }
            if(entry.digest && entry.digest===cached) verified.set(id,copy);
            else entries.push(entry);
        }
    }
    if(!entries.length)return;
    const synced=await inspect(bundle,entries);
    for(const {id,key,digest,copy} of entries){
        if(!synced.includes(id))continue;
        verified.set(id,copy);
        try{if(digest)sessionStorage.setItem(key,digest);}catch{ /* Recheck on the next page. */ }
    }
}

// Use an isolated module worker. No page hooks, IndexedDB writes, game data
// or live list handles are needed to read the local operation history.
if(typeof document==='undefined'){
    const decode=text=>Uint8Array.from(atob(text),c=>c.charCodeAt(0));
    self.onmessage=async({data:{bundle,entries}})=>{
        const synced=[];
        try{
            const source=new URL('device_lists.js',new URL(bundle,self.location.href));
            if(source.origin!==self.location.origin) throw Error();
            const {default:init,account_copy_synced}=await import(source.href);
            await init();
            for(const {id,copy,version} of entries){
                try{
                    if(account_copy_synced(decode(copy),decode(version)))synced.push(id);
                }catch{ /* Malformed documents require the recovery editor. */ }
            }
        }catch{ /* Missing or outdated codec. Leave all copies unverified. */ }
        self.postMessage(synced);
    };
}
