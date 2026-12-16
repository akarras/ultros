'use strict';

// A button behind the fixed phone navigation is inside the viewport for
// Puppeteer. Scroll like a shopper, then check where the actual tap will land.
module.exports=async function activate(page,selector) {
    const target=await page.waitForSelector(selector,{visible:true});
    try{
        await target.evaluate(node=>{
            node.scrollIntoView({block:'center',behavior:'instant'});
            const box=node.getBoundingClientRect();
            const hit=document.elementFromPoint(box.left+box.width/2,box.top+box.height/2);
            if(!node.contains(hit))throw Error((node.id||node.className)+' is covered by '+(hit?.className||hit?.nodeName));
        });
        if(page.viewport()?.hasTouch)await target.tap();
        else await target.click();
    }finally{
        await target.dispose();
    }
};
