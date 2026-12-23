'use strict';

// At phone widths an analyzer keeps its table buttons behind "Table", and its
// column filters and stock behind "Filters". Wider screens show them inline,
// where both of these do nothing.
exports.showTable = async tab => {
    if (await tab.$eval('.tc-view-options', n => n.checkVisibility() &&
        !document.querySelector('#tc-view-options').matches(':popover-open')).catch(() => false)) {
        await tab.click('.tc-view-options');
        await tab.waitForSelector('#tc-view-options:popover-open', {visible:true});
    }
};
exports.hideTable = async tab => {
    if (await tab.$('#tc-view-options:popover-open')) {
        await tab.keyboard.press('Escape');
        await tab.waitForSelector('#tc-view-options:popover-open', {hidden:true});
    }
};
exports.showFilters = async tab => {
    if (await tab.$('#tc-filter-fold:not([open])')) await tab.click('#tc-filter-fold > summary');
};
