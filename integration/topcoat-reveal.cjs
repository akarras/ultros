/** Rows keep everything but their main action in a menu, and removing asks once
 * more inside it. Open whatever is folded around `selector`, outermost first,
 * with the clicks a person would make. Works without page scripts. */
module.exports = async function reveal(tab, selector) {
    for (let step = 0; step < 5; step++) {
        const handle = await tab.evaluateHandle(selector => {
            let closed = null;
            let details = document.querySelector(selector)?.closest('details');
            for (; details; details = details.parentElement.closest('details')) if (!details.open) closed = details;
            return closed?.querySelector(':scope > summary') ?? null;
        }, selector);
        const summary = handle.asElement();
        if (!summary) return;
        await summary.click();
    }
    throw new Error('Still folded: ' + selector);
};
