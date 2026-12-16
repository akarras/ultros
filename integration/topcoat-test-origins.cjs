'use strict';
const assert=require('node:assert/strict');

// Optional second local web replica, sharing only the backing services.
// Pin a browser context including its later tabs to the same web process.
module.exports=function testOrigins(base){
    assert.ok(['127.0.0.1','localhost','[::1]'].includes(base.hostname));
    const other=new URL(base);
    const port=process.env.TEST_COLLABORATOR_PORT;
    if(port){
        assert.match(port,/^[1-9]\d{0,4}$/);
        assert.ok(Number(port)<=65535);
        other.port=port;
        assert.notEqual(other.origin,base.origin,'Use a different local web replica for collaborators');
    }
    const homes=new WeakMap();
    return {
        register(context,owner){
            const home=owner?base:other;
            homes.set(context,home);
            return home.href;
        },
        url(tab,path){
            const home=homes.get(tab.browserContext());
            const dest=new URL(path,home);
            assert.equal(dest.origin,home.origin);
            return dest.href;
        }
    };
};
