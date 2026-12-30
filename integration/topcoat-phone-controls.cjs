'use strict';

// At phone widths an analyzer keeps its table buttons behind "Table". Wider
// screens show them inline, where these do nothing.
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
// The two panels of the bar above a table: tc-limits and tc-model.
const openPanel = exports.openPanel = async (tab, id = 'tc-limits') => {
    const panel = '#tc-filters #' + id;
    if (await tab.$(panel + '[open]')) return;
    await tab.click(panel + ' > summary');
    await tab.waitForSelector(panel + '[open] .tc-panel-body', {visible:true});
};
// Type into the search box above a table and press Enter.
exports.findItem = async (tab, text) => {
    // A triple click can miss the selection while a new page settles, and
    // Backspace would then remove a single letter.
    await tab.click('#tc-filters [name=q]');
    await tab.$eval('#tc-filters [name=q]', input => input.select());
    await tab.keyboard.press('Backspace');
    if (text) await tab.keyboard.type(text);
    const settled = tab.waitForFunction(text => document.readyState !== 'loading' &&
        (new URL(location.href).searchParams.get('q') || '') === text, {}, text);
    await tab.keyboard.press('Enter');
    await settled;
};
// Pick from the bar itself, which applies at once.
exports.choose = async (tab, name, value) => {
    await tab.waitForSelector('#tc-filters[data-live]');
    const settled = tab.waitForFunction((name, value) => document.readyState !== 'loading' &&
        (new URL(location.href).searchParams.get(name) || '') === value, {}, name, value);
    await tab.select('#tc-filters .tc-bar-fields select[name=' + name + ']', value);
    await settled;
};
exports.apply = '#tc-filters .tc-panel[open] .tc-panel-actions button';
// The Filters panel leads to the column filter editor. Without scripting, or
// on a page without the bar, the editor has its own heading to press.
exports.openColumnFilters = async tab => {
    const editor = '#tc-column-filters';
    if (await tab.$(editor + '[open]')) return;
    if (await tab.$eval(editor + ' > summary', n => n.checkVisibility())) {
        await tab.click(editor + ' > summary');
        return;
    }
    await tab.waitForSelector('#tc-filters[data-live]');
    await openPanel(tab);
    await tab.click('#tc-limits .tc-other-column');
    await tab.waitForSelector(editor + '[open]');
};
