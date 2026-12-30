'use strict';
const {test} = require('node:test');
const assert = require('node:assert/strict');
const wallet = import('../ultros/static/workspace-wallet.js');

test('balance updates keep hidden series only within the original character selection', async () => {
    const {walletControls} = await wallet;
    for (const characterId of ['', '42']) {
        const form = new EventTarget();
        const nodes = {
            '#tc-balances input[name=hide]': {form, dataset:{characterId}},
            '.tc-tools': {dataset:{}},
        };
        walletControls({one:selector=>nodes[selector]});
        for (const selected of [characterId, '7', '', characterId]) {
            const formData = new FormData();
            formData.set('character_id', selected);
            formData.set('hide', 'total,7');
            formData.set('include_transfers', 'true');
            form.dispatchEvent(Object.assign(new Event('formdata'), {formData}));
            assert.equal(formData.get('hide'), selected === characterId ? 'total,7' : null);
            assert.equal(formData.get('include_transfers'), 'true');
        }
    }
});

test('deletion dialogs use the server locale and name only the targeted character', async () => {
    const {walletControls} = await wallet;
    const strings = require('../ultros-frontend/ultros-i18n/locales/ja.json');
    const name = 'Astra Moon · Gilgamesh';
    const row = {dataset:{character:'42'}};
    const trigger = (consent, textContent) => Object.assign(new EventTarget(), {
        textContent, dataset:{consent}, closest:()=>consent === 'all' ? null : row,
        setAttribute(key, value) { this[key] = value; },
    });
    const character = trigger('delete', strings.gil_action_delete_char);
    const account = trigger('all', strings.gil_delete_all_button);
    const pause = trigger('pause', strings.gil_action_pause);
    const title = {};
    const message = {dataset:{delete:'このキャラクターのギル残高と取引履歴を削除しますか？', all:strings.gil_delete_all_confirm}};
    const confirm = Object.assign(new EventTarget(), {
        textContent:strings.gil_action_confirm_delete, classList:{toggle() {}},
    });
    const cancel = Object.assign(new EventTarget(), {focus() {}});
    const nodes = {
        '.tc-tools': {dataset:{viewer:'9'}},
        '#tc-consent': Object.assign(new EventTarget(), {showModal() {}, close() {}}),
        '#tc-consent-fallback': {},
        'th a': {textContent:name}, h2:title, p:message, output:{},
        '[value=confirm]': confirm, '[value=cancel]': cancel,
    };
    walletControls({one:selector=>nodes[selector], all:()=>[pause, character, account]});
    // Opening another action first changes the shared dialog's confirm button.
    pause.dispatchEvent(new Event('click'));
    cancel.dispatchEvent(new Event('click'));
    character.dispatchEvent(new Event('click'));
    assert.equal(title.textContent, strings.gil_action_delete_char+' · '+name);
    assert.equal(character['aria-label'], title.textContent);
    assert.equal(message.textContent, message.dataset.delete);
    assert.equal(confirm.textContent, strings.gil_action_confirm_delete);
    cancel.dispatchEvent(new Event('click'));
    account.dispatchEvent(new Event('click'));
    assert.equal(title.textContent, strings.gil_delete_all_button);
    assert.equal(message.textContent, strings.gil_delete_all_confirm);
    assert.equal(confirm.textContent, strings.gil_action_confirm_delete);
});
