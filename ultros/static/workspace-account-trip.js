// The account snapshot supplies the orders and the exact, server-resolved
// destinations. Only the public market and item IDs go to device-stacks.
export async function accountComparison(helpers,read,note,skipped,version,signal){
    const {one,revision,el,runtime}=helpers;
    const editor=one('.tc-tools')?.dataset.device;
    if(!editor || !one('#tc-device-results'))return note;
    const bundle=new URL('device_trips.js',new URL(editor,location.origin)).href;
    const {solve,cards}=await import('./workspace-device-trip.js'+revision);
    const model=read();
    if(signal.aborted || !version || model?.version!==version)return null;
    const {names,worlds,centers,home,limit}=JSON.parse(note.dataset.tripWorker);
    const destinations=new Map(Object.entries(worlds).map(([id,name])=>[Number(id),name]));
    const excluded=Object.keys(centers).map(Number).filter(id=>!destinations.has(id));
    const items=[];
    let units=0;
    for(const {id,item_id,hq,quantity,acquired} of model.rows.values()){
        if(quantity<1 || acquired<0)return note;
        if(quantity<=acquired)continue;
        if(!names[item_id])return note;
        units+=quantity-acquired;
        // The WASM input is a ListItem. It needs no account or list identity.
        items.push({id,list_id:0,item_id,hq,quantity,acquired});
    }
    if(!items.length || !destinations.size || !model.market)return note;
    const input={items,centers,home,limit,excluded,skipped};
    const quote=await solve({bundle,market:model.market,input},signal);
    if(signal.aborted || read()?.version!==version)return null;
    if(quote.units!==units || quote.plans.some(plan=>plan.stops.some(([id])=>!destinations.has(id))))return note;
    return cards(quote,model.rows,destinations,el,row=>names[row.item_id],runtime);
}
