'use strict';
const assert = require('node:assert/strict');

// The harness replaces all third-party responses with empty scripts. A
// visible slot must follow the shared shell even while the drawer changes.
module.exports = async function adPlacements(tab, visit, world) {
    const viewport = tab.viewport();
    const item = '/item/'+world+'/5057';
    async function check(width, rail, anchor) {
        const expected = rail ? 'desktop_rail' : 'item_mid';
        const slot = '[data-placement="'+expected+'"]';
        await tab.waitForSelector(slot+' ins',{visible:true});
        const layout = await tab.evaluate(()=>{
            function active(name) {
                const n=document.querySelector('[data-placement="'+name+'"] ins');
                return !!n && n.offsetWidth>0 && n.offsetHeight>0;
            }
            const dismiss=document.querySelector('.app-bottom-anchor-dismiss')?.getBoundingClientRect();
            return {
                mid:active('item_mid'),bottom:active('item_bottom'),
                rail:active('desktop_rail'),anchor:active('laptop_anchor'),
                fits:document.documentElement.scrollWidth<=innerWidth+1,
                canClose:!active('laptop_anchor') || !!dismiss && dismiss.left>=0 && dismiss.right<=innerWidth
            };
        });
        assert.deepEqual(layout,{mid:!rail,bottom:true,rail,anchor,fits:true,canClose:true},
            'Item ad placement at '+width+'px with rail '+rail);
        // The opt-out link must remain reachable on a filled placement.
        await tab.$eval(slot+' ins',n=>{n.dataset.adStatus='filled'});
        const badge=slot+' .ad-badge-trigger';
        await tab.focus(badge);
        await tab.keyboard.press('Enter');
        await tab.waitForSelector(slot+' .ad-disclaimer-link',{visible:true});
        const link=await tab.$eval(slot+' .ad-disclaimer-link',a=>{
            const rect=a.getBoundingClientRect();
            return [a.getAttribute('href'),rect.left>=0 && rect.right<=innerWidth];
        });
        assert.deepEqual(link,['/settings#ads',true]);
        await tab.keyboard.press('Escape');
        await tab.waitForSelector(slot+' .ad-disclaimer-link',{hidden:true});
    }
    try {
        for(const width of [320,1024,1352,1535,1536,1920]){
            await tab.setViewport({width,height:900,isMobile:width<600,hasTouch:width<600});
            await visit(item);
            await tab.waitForSelector('#ultros-adsbygoogle-loader');
            await tab.waitForFunction(()=>window.adsbygoogle?.length>0);
            await check(width,width>=1536,width>=1024 && width<1536);
            if(width===320) {
                // A blocked loader must still offer preferences without covering
                // the item controls and first quote with a stack of buttons.
                await tab.$eval('#ultros-adsbygoogle-loader',n=>n.dispatchEvent(new Event('error')));
                const notice='.ad-block-notice';
                await tab.waitForSelector(notice,{visible:true});
                assert.ok(await tab.$eval(notice,n=>{
                    const rect=n.getBoundingClientRect();
                    return rect.height<=80 && rect.left>=0 && rect.right<=innerWidth &&
                        n.querySelector('a').getAttribute('href')==='/settings#ads' &&
                        [...n.querySelectorAll('a,button')].every(c=>c.offsetHeight>=44);
                }));
                await tab.focus(notice+' button');
                await tab.keyboard.press('Enter');
                await tab.waitForSelector(notice,{hidden:true});
                assert.equal(await tab.evaluate(()=>localStorage.getItem('ultros_adblock_notice_dismissed')),'1');
            }
            if(width===1352) {
                await tab.click('.side-nav-collapse');
                await check(width,true,false);
                await tab.click('.side-nav-collapse');
                await check(width,false,true);
            }
        }
    } finally {
        await tab.setViewport(viewport);
    }
    console.log('Item ad placements, collapsed rail, dismissal bounds and keyboard opt-out passed');
};
