// Only public recipe data goes in this cache. List records, progress and
// purchase history continue to live in the existing revision-checked store.
const i18n = () => globalThis.__ultrosI18n;
const loc = () => i18n()?.locale?.() || (typeof document !== 'undefined' && (document.documentElement?.dataset?.locale || document.documentElement?.lang)) || 'en';
const t = (key, fallback, vars) => i18n()?.t ? i18n().t(key, vars, fallback) : fallback;
const dbName = () => loc() === 'en' ? 'ultros.device.recipes.v1' : 'ultros.device.recipes.v1.' + loc();
const version=new URL('./',import.meta.url).pathname;
const fresh=new Set();
const catalog={recipes:{},items:{}};
let loaded;
let db;
let cached=true;
const request=op=>new Promise((resolve,reject)=>{
    op.onsuccess=()=>resolve(op.result);
    op.onerror=()=>reject(op.error);
});
async function load(){
    if(loaded)return loaded;
    loaded=(async()=>{
        try{
            const opening=indexedDB.open(dbName(),1);
            opening.onupgradeneeded=()=>{
                opening.result.createObjectStore('recipes');
                opening.result.createObjectStore('items');
            };
            db=await request(opening);
            db.onversionchange=()=>{db.close();db=null;};
            const tx=db.transaction(['items','recipes']);
            const [items,recipes]=await Promise.all(['items','recipes'].map(k=>request(tx.objectStore(k).getAll())));
            for(const row of items)catalog.items[row.id]=row.value;
            for(const row of recipes){
                catalog.recipes[row.id]=row.value;
                if(row.version===version)fresh.add(row.id);
            }
        }catch{cached=false;}
    })();
    return loaded;
}
async function cache(data){
    for(const key of Object.keys(data.recipes))fresh.add(Number(key));
    Object.assign(catalog.recipes,data.recipes);
    Object.assign(catalog.items,data.items);
    if(!db)return;
    try{
        const tx=db.transaction(['items','recipes'],'readwrite');
        const commit=new Promise((resolve,reject)=>{
            tx.oncomplete=resolve;
            tx.onabort=tx.onerror=()=>reject(tx.error);
        });
        for(const kind of ['items','recipes']){
            const store=tx.objectStore(kind);
            for(const [key,value] of Object.entries(data[kind])){
                const id=Number(key);
                store.put({id,version,value},id);
            }
        }
        await commit;
    }catch{cached=false;}
}

async function fetchData(path,input){
    const q=path==='recipes'&&loc()!=='en'?'?lang='+encodeURIComponent(loc()):'';
    const result=await fetch('/market-beta/device-'+path+q,{method:'POST',redirect:'error',cache:'no-store',
        headers:{'Content-Type':'application/json'},body:JSON.stringify(input)});
    if(!result.ok)throw Error('Unavailable');
    return result.json();
}

async function recipes(ids){
    await load();
    const remaining=[...new Set(ids)].filter(id=>!fresh.has(id));
    if(navigator.onLine){
        for(let i=0;i<remaining.length;i+=48){
            const group=remaining.slice(i,i+48);
            try{await cache(await fetchData('recipes',{recipes:group}));}
            catch{ /* A cached older catalog is still usable offline. */ }
        }
    }
    return remaining.every(id=>catalog.recipes[id]);
}

// Reduce the WASM input to the reachable graph, even for a device that has
// opened hundreds of different projects. Never pass an entire game pack.
function subset(ids){
    const recipes={},items={},queue=ids.slice();
    while(queue.length){
        const id=queue.pop();
        if(recipes[id])continue;
        const value=catalog.recipes[id];
        if(!value)throw Error('Missing recipe');
        recipes[id]=value;
        for(const child of [value.recipe.output,...value.recipe.ingredients.map(r=>r[0])]){
            if(items[child])continue;
            const item=catalog.items[child];
            if(!item)throw Error('Missing material');
            items[child]=item;
            if(item.recipe)queue.push(item.recipe);
        }
    }
    return {recipes,items};
}

export async function prepare(request){
    const ids=request.targets.map(t=>t.recipe_id);
    for(const c of request.craft_choices||[])if(c.recipe_id)ids.push(c.recipe_id);
    if(!await recipes(ids))throw Error('Reconnect to download the recipes for this project.');
}

export async function project(doc,raw,offline){
    const manual=raw.items.filter(r=>r.quantity>0);
    const ids=[...raw.targets.map(t=>t[0]),...raw.sources];
    await load();
    if(!offline)await recipes(ids);
    try{
        const data=subset(ids);
        const info=JSON.parse(doc.plan(JSON.stringify({catalog:data})));
        return {...raw,manual,plan:info,items:info.items,ingredients:data.items,
            savedRecipes:cached,oldRecipes:ids.some(id=>!fresh.has(id))};
    }catch(error){
        return {...raw,manual,items:manual,planError:typeof error==='string'?error:'Reconnect to download missing recipes.'};
    }
}

export async function quote(doc,state,market){
    const ids=state.plan.prices;
    const data=subset([...state.targets.map(t=>t[0]),...state.sources]);
    const listings=[];
    for(let i=0;i<ids.length;i+=64){
        const rows=await fetchData('stacks',{market,ids:ids.slice(i,i+64)});
        if(listings.length+rows.length>75000)throw Error('Choose a smaller market');
        for(const row of rows)listings.push(row);
    }
    return JSON.parse(doc.plan(JSON.stringify({catalog:data,listings,optimize:true})));
}

export async function find(item){
    await load();
    let group;
    if(navigator.onLine){
        try{
            group=await fetchData('recipes',{item});
            await cache(group);
        }catch{ /* Offline catalog below. */ }
    }
    return Object.values(group?.recipes||catalog.recipes)
        .filter(r=>r.recipe.output===item).sort((a,b)=>a.recipe.id-b.recipe.id);
}

// These controls share the document editor's undo history and transaction.
// Nothing is displayed as saved until the IndexedDB revision check succeeds.
const jobs=['CRP','BSM','ARM','GSM','LTW','WVR','ALC','CUL'];

export function render(root,state,{el,button,apply,number,price}){
    const panel=root.querySelector('#dl-project');
    const oldFocus=panel.contains(document.activeElement)?document.activeElement.closest('[data-step]')?.dataset.step:null;
    const expanded=new Set([...panel.querySelectorAll('details[open]')].map(d=>d.dataset.view));
    panel.replaceChildren();
    panel.hidden=!state.project;
    if(!state.project)return;
    const plan=state.plan;
    const action=(label,run)=>button(label,label,run);
    function input(form,text,name,value,min,max){
        const label=el('label',text);
        const control=el('input');
        Object.assign(control,{type:'number',name,min,max,required:true,value});
        label.append(control);
        form.append(label);
        return control;
    }
    function submit(form,label,run){
        const control=el('button',label);
        control.type='submit';
        form.append(control);
        form.onsubmit=e=>{e.preventDefault();run();};
    }
    function props(form,label,options,current){
        const holder=el('label',label),control=el('select');
        for(const [value,name] of options)control.add(new Option(name,String(value)));
        control.value=String(current);
        holder.append(control);
        form.append(holder);
        return control;
    }
    function more(label,key){
        const details=el('details');
        details.dataset.view=key;
        details.open=expanded.has(key);
        details.append(el('summary',label));
        return details;
    }
    function link(name,path){
        const a=el('a',name);
        a.href=path;
        return a;
    }
    function icon(title,item){
        if(root.hasAttribute('data-offline-editor')||!navigator.onLine)return;
        const img=el('img',undefined,'dl-icon');
        Object.assign(img,{alt:'',width:34,height:34,loading:'lazy',src:'/static/itemicon/'+item+'?size=Small'});
        title.prepend(img);
    }
    function money(label,value){
        const row=el('span',label+' ');
        row.append(value==null?el('span','—'):el('span',number(value),'tc-gil'));
        return row;
    }
    const heading=el('div',undefined,'tc-title');
    heading.append(el('h2','Crafting project'),link(t('shopping_list','Shopping list')+' ↓','#dl-shopping'));
    const options=el('form',undefined,'tc-controls');
    if(!plan){
        panel.append(heading,el('p',state.planError+' Only manual items are shown below. Saved progress is unchanged.','tc-note'));
        const fallback=el('ul');
        for(const [id,count,done] of state.targets)fallback.append(el('li','Recipe #'+id+' · '+number(done)+' / '+number(count)));
        panel.append(fallback,action(loc()==='en'?'Retry recipes':t('retry','Retry'),()=>location.reload()));
        return;
    }
    const crystals=props(options,'Crystals',[[0,'Include'],[1,'Exclude']],+plan.exclude);
    const vendors=props(options,'Shops',[[0,'Exclude'],[1,'Include']],+plan.vendors);
    submit(options,loc()==='en'?'Save options':t('save','Save'),()=>apply({action:'options',exclude:crystals.value==='1',vendors:vendors.value==='1'}));
    heading.append(options);
    panel.append(heading);
    if(!state.savedRecipes)panel.append(el('p','This browser could not cache the recipe data. Offline editing may be limited.','tc-note'));
    if(state.oldRecipes)panel.append(el('p','Using a previously saved recipe catalog. Reconnect to check for changes.','tc-note'));
    const summary=el('div',undefined,'tc-controls dl-project-summary');
    summary.append(el('span',number(plan.summary.done)+' / '+number(plan.summary.steps)+(plan.summary.steps===1?' step':' steps')),
        el('span',number(plan.summary.acquired)+' / '+number(plan.summary.need)+' materials'));
    if(!root.hasAttribute('data-offline-editor')){
        const output=el('div');
        output.setAttribute('role','status');
        const check=action('Compare craft vs. buy',async()=>{
            check.disabled=true;
            output.textContent='Checking whole stacks…';
            try{
                const estimate=await price();
                if(!check.isConnected)return;
                const result=el('div',undefined,'dl-recommendation');
                const costs=el('div',undefined,'tc-controls');
                costs.append(money(estimate.summary.unpriced?'Partial cost':'Full project',estimate.summary.cost),
                    money('Buy finished',estimate.summary.finished));
                const suggestion=estimate.suggestion;
                if(suggestion){
                    costs.append(money('Craft intermediates',suggestion.craft),money('Buy intermediates',suggestion.buy),
                        money('Suggested',suggestion.cost));
                    if(suggestion.missing||suggestion.buyMissing||suggestion.craftMissing){
                        result.append(el('p','Units without prices · Craft '+number(suggestion.craftMissing)+
                            ' · Buy '+number(suggestion.buyMissing)+' · Suggested '+number(suggestion.missing)+'.','tc-note'));
                    }
                    if(suggestion.revisions.length){
                        const changes=el('ul');
                        for(const [id,recipe] of suggestion.revisions){
                            const name=state.ingredients[id]?.name||t('item','Item')+' #'+id;
                            changes.append(el('li',name+(recipe?' · Craft #'+recipe:' · Buy')));
                        }
                        result.append(changes,action('Apply suggestions',()=>apply({action:'optimize',choices:suggestion.revisions})));
                    }else result.append(el('p','No changes suggested.'));
                }
                result.prepend(costs);
                output.replaceChildren(result);
            }catch{
                output.textContent='Choose a market or reconnect to compare. If the order is large, try a single world.';
            }finally{check.disabled=false;}
        });
        summary.append(check,output);
    }
    panel.append(summary);
    const targets=more('Finished items · '+number(plan.targets.length),'targets');
    if(!panel.dataset.mounted)targets.open=true;
    targets.className='dl-group';
    panel.append(targets);
    for(const target of plan.targets){
        const article=el('article',undefined,'dl-step');
        article.dataset.step='target-'+target.id;
        const title=el('div');
        icon(title,target.item);
        title.append(link(target.name,'/recipe/'+target.id),el('small',target.job+' '+target.level+' · '+
            number(target.crafts)+' crafts · '+target.readiness));
        const form=el('form',undefined,'tc-controls');
        const count=input(form,'Target units','count',target.count,1,1000000);
        const done=input(form,'Completed','completed',target.completed,0,target.count);
        count.oninput=()=>{done.max=count.value;};
        submit(form,loc()==='en'?'Save target':t('save','Save'),()=>apply({action:'target',recipe:target.id,count:count.valueAsNumber,completed:done.valueAsNumber}));
        const remove=more(t('remove','Remove'),'remove-'+target.id);
        remove.append(action(loc()==='en'?'Confirm removal':t('confirm','Confirm'),()=>apply({action:'remove_target',recipe:target.id})));
        article.append(title,form,remove);
        targets.append(article);
    }

    const steps=more('Crafting order · '+number(plan.steps.length),'order');
    if(!panel.dataset.mounted)steps.open=true;
    steps.className='dl-group';
    panel.dataset.mounted='1';
    if(plan.steps.length)panel.append(steps);
    for(const s of plan.steps){
        const article=el('article',undefined,'dl-step');
        article.dataset.step='item-'+s.item;
        const title=el('div');
        icon(title,s.item);
        title.append(link(s.name,'/recipe/'+s.id),
            el('small',number(s.needed)+' needed · '+s.readiness),
            el('small',number(s.remaining)+' '+(loc()==='en'?'remaining':t('remaining','Remaining'))+' · Yields '+number(s.yield)+(s.surplus?' · '+number(s.surplus)+' extra':'')));
        const form=el('form',undefined,'tc-controls');
        const source=props(form,'Source',[[0,'Buy'],[s.id,'Craft · '+s.job+' #'+s.id]],s.mode==='buy'?0:s.id);
        const stock=input(form,loc()==='en'?'On hand':t('on_hand','On-hand items'),'stock',s.owned,0,1000000);
        const done=input(form,'Crafts done','done',s.crafted,0,s.crafts);
        done.parentElement.hidden=source.value==='0';
        source.onchange=()=>{done.parentElement.hidden=source.value==='0';};
        submit(form,loc()==='en'?'Save step':t('save','Save'),()=>apply({action:'source',item:s.item,recipe:+source.value||null,
            owned:stock.valueAsNumber,crafted:done.valueAsNumber}));
        article.append(title,form);
        if(s.ingredients.length){
            const list=more('Ingredients','step-'+s.item);
            const details=el('ul');
            for(const [id,name,need,available] of s.ingredients){
                const row=el('li');
                row.append(link(name,'/item/'+id),el('span',' · '+number(available)+' / '+number(need),available>=need?'tc-gain':'tc-dim'));
                details.append(row);
            }
            list.append(details);
            article.append(list);
        }
        steps.append(article);
    }
    if(oldFocus)panel.querySelector('[data-step="'+oldFocus+'"] input:not([type=hidden])')?.focus({preventScroll:true});
}

export async function searchTarget(container,id,name,{button,apply,el}){
    container.replaceChildren(el('p',loc()==='en'?'Looking up recipes…':t('loading','Loading…')));
    const choices=await find(id);
    if(!container.isConnected)return;
    container.replaceChildren();
    if(!choices.length)container.append(el('p',navigator.onLine?'No recipes available for '+name+'.':'No saved recipe for this item. Reconnect to look it up.'));
    for(const {recipe,job,level} of choices){
        const label=name+' · '+(jobs[job]||'Recipe')+' '+level+' · #'+recipe.id+' · Yields '+recipe.yield_amount;
        const add=button(label,'Add target '+label,()=>{
            container.replaceChildren();
            void apply({action:'add_targets',request:{targets:[{recipe_id:recipe.id,count:1}]}});
        });
        add.dataset.recipe=String(recipe.id);
        container.append(add);
    }
    container.append(button(t('close','Close'),'Close recipe results',()=>container.replaceChildren()));
}
