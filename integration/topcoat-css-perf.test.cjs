'use strict';
const test = require('node:test');
const assert = require('node:assert/strict');
const {readdirSync, readFileSync} = require('node:fs');
const {join} = require('node:path');

const STATIC_DIR = join(__dirname, '../ultros/static');
const WORKSPACE_CSS_FILES = readdirSync(STATIC_DIR)
    .filter(name => /^workspace(?:-[a-z-]+)?\.css$/.test(name))
    .sort();

function readSheet(name) {
    return readFileSync(join(STATIC_DIR, name), 'utf8');
}

function stripComments(css) {
    return css.replace(/\/\*[\s\S]*?\*\//g, '');
}

/**
 * Validate lexical balance of comments, string literals, braces and parentheses
 * across a CSS stylesheet.
 */
function assertBalancedCss(name, css) {
    let i = 0;
    let braceDepth = 0;
    let parenDepth = 0;
    let line = 1;
    while (i < css.length) {
        const ch = css[i];
        const next = css[i + 1];
        if (ch === '\n') {
            line += 1;
            i += 1;
            continue;
        }
        if (ch === '/' && next === '*') {
            const close = css.indexOf('*/', i + 2);
            assert.notEqual(close, -1, `${name}:${line}: unclosed CSS comment`);
            for (let k = i; k < close + 2; k += 1) {
                if (css[k] === '\n') line += 1;
            }
            i = close + 2;
            continue;
        }
        if (ch === '"' || ch === "'") {
            const quote = ch;
            const startLine = line;
            i += 1;
            let closed = false;
            while (i < css.length) {
                if (css[i] === '\\') {
                    i += 2;
                    continue;
                }
                if (css[i] === '\n') line += 1;
                if (css[i] === quote) {
                    closed = true;
                    i += 1;
                    break;
                }
                i += 1;
            }
            assert.ok(closed, `${name}:${startLine}: unclosed string literal`);
            continue;
        }
        if (ch === '{') braceDepth += 1;
        else if (ch === '}') {
            braceDepth -= 1;
            assert.ok(braceDepth >= 0, `${name}:${line}: unexpected closing brace`);
        } else if (ch === '(') parenDepth += 1;
        else if (ch === ')') {
            parenDepth -= 1;
            assert.ok(parenDepth >= 0, `${name}:${line}: unexpected closing paren`);
        }
        i += 1;
    }
    assert.equal(braceDepth, 0, `${name}: unbalanced curly braces (depth ${braceDepth})`);
    assert.equal(parenDepth, 0, `${name}: unbalanced parentheses (depth ${parenDepth})`);
}

test('all workspace CSS files have balanced braces, parens, strings and comments', () => {
    assert.ok(WORKSPACE_CSS_FILES.length >= 15, 'expected workspace stylesheets to exist');
    for (const name of WORKSPACE_CSS_FILES) {
        assertBalancedCss(name, readSheet(name));
    }
});

test('no wide document-root or ancestor :has() regressions remain in workspace CSS', () => {
    const forbidden = [
        [/html:has\(\s*#tc-page\b/i, 'universal/root html:has(#tc-page)'],
        [/\bbody:(?:not\()?:has\(/i, 'document-root body:has(...)'],
        [/\.app-shell:has\(\s*#ultros-workspace\s*\)/i, 'redundant .app-shell:has(#ultros-workspace)'],
        [/#tc-page:(?:not\()?:has\(\s*#tc-dense:checked\s*\)/i, 'page-wide #tc-page:has(#tc-dense:checked)'],
        [/#tc-page:has\(\s*#overview\b/i, 'page-wide #tc-page:has(#overview...)'],
    ];
    for (const name of WORKSPACE_CSS_FILES) {
        const css = stripComments(readSheet(name));
        for (const [pattern, label] of forbidden) {
            assert.equal(pattern.test(css), false, `${name} must not contain ${label}`);
        }
    }
});

test('no symbol-font fallback glyphs remain in CSS pseudo-element content rules', () => {
    // Arrows (U+2190..U+21FF), geometric shapes (U+25A0..U+25FF), dingbats (U+2700..U+27BF)
    // trigger fallback symbol-font loading and text shaping during first paint.
    const symbolGlyph = /[\u2190-\u21FF\u25A0-\u25FF\u2700-\u27BF]/;
    const contentDecl = /(?:^|[;{\s])content\s*:\s*([^;{}]+)/g;
    for (const name of WORKSPACE_CSS_FILES) {
        const css = stripComments(readSheet(name));
        for (const match of css.matchAll(contentDecl)) {
            const value = match[1].trim();
            assert.equal(
                symbolGlyph.test(value),
                false,
                `${name}: pseudo-element content uses symbol-font glyph: ${value}`,
            );
        }
    }
});

test('expensive backdrop-filter blur is removed from fixed bars and gated on dialogs', () => {
    const foundation = stripComments(readSheet('workspace-foundation.css'));
    assert.equal(
        /backdrop-filter\s*:/i.test(foundation),
        false,
        'workspace-foundation.css must not use backdrop-filter on sticky/fixed bars',
    );
    for (const name of WORKSPACE_CSS_FILES) {
        const css = stripComments(readSheet(name));
        if (!/backdrop-filter\s*:/i.test(css)) continue;
        assert.match(
            css,
            /@media[^{]*prefers-reduced-transparency\s*:\s*no-preference[^{]*\{[^}]*backdrop-filter\s*:/s,
            `${name}: backdrop-filter must be gated behind prefers-reduced-transparency: no-preference`,
        );
    }
});

test('every content-visibility: auto rule specifies contain-intrinsic-size and avoids sticky', () => {
    for (const name of WORKSPACE_CSS_FILES) {
        const css = stripComments(readSheet(name));
        const blocks = [...css.matchAll(/\{([^{}]*content-visibility\s*:\s*auto[^{}]*)\}/g)];
        for (const [, body] of blocks) {
            assert.match(
                body,
                /contain-intrinsic-size\s*:/,
                `${name}: content-visibility: auto rule must declare contain-intrinsic-size`,
            );
            assert.equal(
                /position\s*:\s*sticky/.test(body),
                false,
                `${name}: content-visibility: auto must not be combined with position: sticky`,
            );
        }
    }
});
