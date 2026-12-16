'use strict';
const assert = require('node:assert/strict');

// Read what the browser received. Copying a 72px mark to several filenames
// leaves the install manifest invalid even though every URL returns 200.
module.exports = async function checkSiteIcons(tab) {
    const icons = await tab.evaluate(async () => {
        const manifest = document.querySelector('link[rel=manifest]').href;
        const install = (await (await fetch(manifest)).json()).icons;
        const links = [...document.querySelectorAll('link[rel=icon],link[rel=apple-touch-icon]')];
        const files = [
            ...links.map(link => ({src:link.href,sizes:link.sizes.value,type:link.type})),
            ...install.map(icon => ({...icon,src:new URL(icon.src,manifest).href})),
        ];
        return Promise.all(files.map(async ({src,sizes,type}) => {
            const response = await fetch(src);
            const blob = await response.blob();
            if (!response.ok || (type && type !== blob.type)) throw Error('Icon response '+src);
            const bitmap = await createImageBitmap(blob);
            const actual = bitmap.width+'x'+bitmap.height;
            bitmap.close();
            if (sizes !== actual) throw Error(src+' declares '+sizes+' but is '+actual);
            return actual;
        }));
    });
    for (const size of [16,32,180,192,512]) assert.ok(icons.includes(size+'x'+size));
};
