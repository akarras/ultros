const { test } = require('node:test');
const assert = require('node:assert/strict');
const { readFileSync, readdirSync } = require('node:fs');
const { spawnSync } = require('node:child_process');
const { resolve } = require('node:path');

const read = path => readFileSync(resolve(__dirname, '..', path), 'utf8');

// A failed dynamic import leaves the server snapshot intact, so asserts on
// its text can still pass when a rarely opened editor doesn't start.
test('all workspace modules parse, including deferred editors and workers', () => {
    const dir = resolve(__dirname, '..', 'ultros/static');
    const modules = readdirSync(dir).filter(name =>
        /^(workspace(-[\w-]+)?|device-[\w-]+|guest-list-store)\.m?js$/.test(name));
    assert.ok(modules.includes('workspace.js'));
    for (const name of modules) {
        const result = spawnSync(process.execPath, ['--input-type=module', '--check'], {
            input: readFileSync(resolve(dir, name)), encoding: 'utf8'
        });
        assert.equal(result.status, 0, name + '\n' + (result.stderr || result.error));
    }
});

// Count leaf routes. Parent layouts do not add URLs, but their empty-path
// index routes do. Optional parameters and catchalls remain single patterns.
function routes(source) {
    const parents = [];
    const leaves = [];
    const declarations = [...source.matchAll(/<(\/?)(ParentRoute|Route)\b([^>]*)>/gs)];
    for (const [, closing, kind, props] of declarations) {
        if (closing) {
            if (kind === 'ParentRoute') {
                assert.ok(parents.length, 'Unmatched parent route');
                parents.pop();
            }
            continue;
        }
        const path = props.match(/\bpath\s*=\s*path!\(\s*"([^"]*)"\s*\)/);
        assert.ok(path, 'Update route inventory parser for ' + props.slice(0, 80));
        if (kind === 'ParentRoute') parents.push(path[1]);
        else leaves.push('/' + [...parents, path[1]].filter(Boolean).join('/'));
    }
    assert.equal(parents.length, 0);
    assert.ok(leaves.includes('/'));
    return leaves.sort();
}

test('the beta inventory covers each declared Ultros page exactly once', () => {
    const spec = read('docs/architecture/topcoat-routes.md');
    const table = [];
    const totals = {};
    for (const [, mode, patterns] of spec.matchAll(/^\| (Topcoat|Shared SSR|Leptos|Not found|Redirect) \| ([^|]+) \|/gm)) {
        const names = patterns.split(', ').map(v => v.slice(1, -1));
        table.push(...names);
        totals[mode] = (totals[mode] ?? 0) + names.length;
    }
    assert.equal(new Set(table).size, table.length, 'Duplicate route in the beta inventory');
    assert.deepEqual(table.sort(), routes(read('ultros-frontend/ultros-app/src/lib.rs')));
    assert.deepEqual(totals, {Topcoat: 54, 'Not found': 1, Redirect: 2},
        'Update the inventory summary when a route changes renderers');
});
