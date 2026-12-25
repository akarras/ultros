'use strict';
const assert = require('node:assert/strict');
const {join} = require('node:path');
const {showTable,hideTable} = require('./topcoat-phone-controls.cjs');

async function denseResults(tab, url) {
    const result = await tab.goto(url.href,{waitUntil:'domcontentloaded',timeout:90000});
    assert.equal(result.headers()['x-ultros-renderer'],'server',url.pathname);
    await tab.waitForSelector('#tc-dense[data-ready]',{visible:true});
    if (!await tab.$eval('#tc-dense',n=>n.checked)) await tab.click('#tc-dense');
    assert.ok(await tab.$eval('#tc-dense',n=>n.checked));
    assert.ok(await tab.$eval('#tc-trades tbody tr',n=>getComputedStyle(n).display==='table-row'));
}

async function layouts(browser,base,world,artifacts) {
    const context=await browser.createBrowserContext();
    const tab=await context.newPage();
    const errors=[];
    tab.on('pageerror',error=>errors.push(error.message));
    tab.setDefaultTimeout(25000);
    const open=async path=>{
        const r=await tab.goto(new URL(path,base).href,{waitUntil:'domcontentloaded',timeout:90000});
        assert.equal(r.headers()['x-ultros-renderer'],'server',path);
        await tab.waitForSelector('#tc-dense');
    };
    const toggle=async()=>{
        await showTable(tab);
        await tab.focus('#tc-dense');
        await tab.keyboard.press('Space');
        await hideTable(tab);
    };
    const geometry=async(dense,kind)=>{
        const details=await tab.evaluate(()=>{
            const table=document.querySelector('#tc-trades, .tc-scroll table.tc-compact');
            const wrap=table.closest('.tc-scroll');
            const tr=table.tBodies[0].rows[0];
            const header=table.tHead.rows[0].cells[0];
            const before=tr.cells[0].getBoundingClientRect().left;
            const top=header.getBoundingClientRect().top;
            wrap.scrollLeft=wrap.scrollWidth;
            wrap.scrollTop=100;
            const shift=Math.abs(tr.cells[0].getBoundingClientRect().left-before);
            const climb=Math.abs(header.getBoundingClientRect().top-top);
            const dx=wrap.scrollLeft;
            const dy=wrap.scrollTop;
            wrap.scrollLeft=0;
            wrap.scrollTop=0;
            return {enabled:document.querySelector('#tc-dense').checked,
                row:getComputedStyle(tr).display, width:tr.cells[0].getBoundingClientRect().width,
                view:wrap.clientWidth,shift,climb,dx,dy,extra:document.documentElement.scrollWidth-innerWidth};
        });
        assert.equal(details.enabled,dense,kind);
        assert.ok(details.extra<2,kind+' must fit the viewport');
        // An analyzer card is one compact block, an explorer row wraps one
        // line of details below the name, and the rest are grids.
        const card={cards:'block','native explorer':'flex'}[kind]||'grid';
        assert.equal(details.row,dense?'table-row':card,kind);
        if(dense){
            assert.ok(details.dx>0,kind+' missing horizontal scroll');
            assert.ok(details.width<details.view*.60,kind+' pinned name leaves no space for a price');
            assert.ok(details.shift<=1,kind+' first column moved');
            if(details.dy>0)assert.ok(details.climb<=1,kind+' header moved');
        }
    };
    try{
        await tab.setCookie(...Object.entries({TOPCOAT:'1',theme_mode:'dark',theme_palette:'ishgard',HIDE_ADS:'true',HOME_WORLD:world})
            .map(([name,value])=>({name,value,url:base.href})));
        for(const width of [320,390]){
            await tab.setViewport({width,height:844,isMobile:true,hasTouch:true});
            const view='/scrip-sources/'+world+'?scrip=PurpleGatherers&rank=amount';
            await open(view);
            await tab.waitForSelector('#tc-dense[data-ready]');
            const before=tab.url();
            const snapshot=()=>tab.$eval('#tc-trades',async table=>{
                const path=performance.getEntriesByType('resource').find(r=>new URL(r.name).pathname.endsWith('/workspace-analysis.js'))?.name;
                const {pageCsv}=await import(path||'/static/workspace-analysis.js');
                // A whole-market table draws only the rows near the screen.
                return [pageCsv(table).split('\r\n').slice(0,6),document.querySelector('.tc-export-all')?.href];
            });
            const prices=await snapshot();
            await geometry(false,'cards');
            await toggle();
            await geometry(true,'analyzer');
            const visible=await tab.$eval('#tc-trades',table=>{
                const edge=table.closest('.tc-scroll').getBoundingClientRect().right;
                return [...table.tHead.rows[0].cells].filter(th=>th.getBoundingClientRect().right<=edge+1)
                    .map(th=>th.textContent.trim());
            });
            assert.ok(visible.includes('Cost'),'Cost clips at '+width);
            if(width>=390)assert.ok(visible.includes('Scrips'),'Payout clips at '+width);
            assert.equal(tab.url(),before);
            assert.deepEqual(await snapshot(),prices);
            // A partial sort link at either edge can receive keyboard
            // focus behind the pinned column or outside the viewport.
            await tab.focus('#tc-results .tc-scroll');
            const count=(await tab.$$('#tc-trades thead a')).length;
            assert.ok(count>2);
            for(let i=0;i<count;i++){
                await tab.keyboard.press('Tab');
                assert.ok(await tab.evaluate(()=>{
                    const a=document.activeElement;
                    const b=a.getBoundingClientRect();
                    return a.matches('#tc-trades thead a') &&
                        a.contains(document.elementFromPoint(b.left+b.width/2,b.top+b.height/2));
                }),'Sort link '+i+' is obscured at '+width);
            }
            await tab.$eval('#tc-results .tc-scroll',n=>{n.scrollLeft=0;scrollTo({top:0,behavior:'instant'});});
            if(artifacts)await tab.screenshot({path:join(artifacts,'dense-'+width+'.png')});
            await open('/items?world='+world);
            await tab.waitForSelector('#tc-dense[data-ready]');
            await geometry(true,'explorer');
            await open('/currency-exchange/25?world='+world+'&show=all');
            await tab.waitForSelector('#tc-dense[data-ready]');
            await geometry(true,'exchange');
            await toggle();
            await geometry(false,'exchange cards');
        }
        // A price check must not cost the reader their place on a long
        // second or third page. Cover both document and nested scroll.
        for (const width of [1360,390]) {
            await tab.setViewport({width,height:850,hasTouch:width<600,isMobile:width<600});
            await open('/items?world='+world+'&page=3&sort=ilvl');
            await tab.waitForSelector('#tc-dense[data-ready]');
            if(!await tab.$eval('#tc-dense',n=>n.checked))await toggle();
            const link='#tc-explorer tbody tr:nth-child(26) a[href^="/item/"]';
            await tab.$eval(link,async a=>{
                await document.fonts.ready;
                a.scrollIntoView({block:'center',behavior:'instant'});
                a.focus({preventScroll:true});
            });
            const state=()=>tab.$eval(link,a=>({
                href:a.href,query:location.search,focus:a===document.activeElement,
                dense:document.querySelector('#tc-dense').checked,
                top:Math.round(a.getBoundingClientRect().top),windowY:Math.round(scrollY),
                tableY:Math.round(a.closest('.tc-scroll').scrollTop)
            }));
            const before=await state();
            assert.ok(before.focus && before.dense && before.tableY>0);
            assert.ok(before.top>0 && before.top<850);
            await tab.keyboard.press('Enter');
            await tab.waitForSelector('#overview h1');
            assert.equal(tab.url(),before.href);
            await tab.goBack({waitUntil:'domcontentloaded'});
            await tab.waitForSelector('#tc-dense[data-ready]');
            await tab.waitForSelector(link);
            await tab.evaluate(()=>new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r))));
            assert.deepEqual(await state(),before,'Back lost the selected row at '+width);
        }
        await tab.setJavaScriptEnabled(false);
        await open('/items?world='+world+'&page=2');
        await geometry(false,'native explorer');
        await toggle();
        await geometry(true,'native table');
        // A cold, script-free GET must retain the actual query. Follow
        // the form and the returned link instead of inventing page URLs.
        await tab.setViewport({width:320,height:760,isMobile:true,hasTouch:true});
        for (const path of [
            '/items?world='+world+'&sort=ilvl&page=2',
            '/currency-exchange/25?world='+world+'&show=all&page=2',
            '/scrip-sources/'+world+'?scrip=PurpleGatherers&rank=amount&page=2'
        ]) {
            await open(path);
            const input='.tc-grid-pager [name=page]';
            const last=await tab.$eval(input,n=>Number(n.max));
            assert.ok(last>=3,path);
            const targets=await tab.$eval('.tc-grid-pager',pager=>{
                const controls=[...pager.querySelectorAll('input[type=number],a,button')];
                return [document.body.scrollWidth<=innerWidth, controls.every(c=>c.offsetHeight>=44),
                    Math.max(...controls.map(c=>c.getBoundingClientRect().top))-
                    Math.min(...controls.map(c=>c.getBoundingClientRect().top))<2];
            });
            assert.deepEqual(targets,[true,true,true],path+' pager fit');
            await tab.$eval(input,n=>{n.focus();n.select();});
            await tab.keyboard.type(String(last));
            await Promise.all([tab.waitForNavigation({waitUntil:'domcontentloaded'}),tab.keyboard.press('Enter')]);
            const result=new URL(tab.url());
            assert.equal(result.hash,'#tc-table-page');
            assert.deepEqual(result.searchParams.getAll('page'),[String(last)]);
            for(const [key,value] of new URL(path,base).searchParams) {
                if(key!=='page')assert.equal(result.searchParams.get(key),value,path+' '+key);
            }
            await tab.waitForSelector('#tc-table-page');
            assert.equal(await tab.$('.tc-grid-pager [rel=next]'),null);
            const prev='.tc-grid-pager [rel=prev]';
            await Promise.all([tab.waitForNavigation({waitUntil:'domcontentloaded'}),tab.click(prev)]);
            assert.equal(new URL(tab.url()).searchParams.get('page'),String(last-1));
        }
        console.log('Native page jumps, last-page links and filter retention passed');
        assert.deepEqual(errors,[]);
        console.log('Dense tables, pinned headers and item names, CSV stability, Back navigation and native toggle passed');
    }finally{await context.close();}
}

module.exports={denseResults,layouts};
