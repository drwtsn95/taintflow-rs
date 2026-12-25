"use strict";
// AST normalization for comparing Babel and Rust output modulo formatting:
// acorn (latest) → drop init-less `var` declarators of identifiers absent from the
// input → rename identifiers absent from the input to $t1… by first appearance →
// astring. Comments are not printed; literal `raw`s are dropped (quote style, number
// spelling).
const acorn = require("acorn");
const astring = require("astring");

const RUNTIME = "taintflow";
const PARSE = {ecmaVersion: "latest", allowHashBang: true, allowReturnOutsideFunction: false};

function forEachChild(node, fn) {
    for (const key of Object.keys(node)) {
        if (key === "loc" || key === "range") continue;
        const v = node[key];
        if (Array.isArray(v)) {
            for (const x of v) if (x && typeof x.type === "string") fn(x, node, key);
        } else if (v && typeof v.type === "string") fn(v, node, key);
    }
}

function visit(node, fn, parent = null, key = null) {
    fn(node, parent, key);
    forEachChild(node, (c, p, k) => visit(c, fn, p, k));
}

/** Identifier nodes that name a binding/reference (not a property name). */
function isNameIdentifier(node, parent, key) {
    if (node.type !== "Identifier") return false;
    if (!parent) return true;
    if (parent.type === "MemberExpression" && key === "property" && !parent.computed) return false;
    if ((parent.type === "Property" || parent.type === "MethodDefinition" || parent.type === "PropertyDefinition") &&
        key === "key" && !parent.computed) return false;
    return true;
}

/** Names of bindings/references of `ast` (property names do not count: Babel's uids may reuse them). */
function identifierNames(ast) {
    const names = new Set();
    visit(ast, (n, parent, key) => {
        if (isNameIdentifier(n, parent, key)) names.add(n.name);
    });
    return names;
}

function parse(code, sourceType) {
    return acorn.parse(code, {...PARSE, sourceType});
}

/** Removes init-less declarators of `isNew` names; empty declarations disappear. */
function dropTempDeclarators(ast, isNew) {
    visit(ast, (n) => {
        for (const key of ["body", "consequent"]) {
            if (!Array.isArray(n[key])) continue;
            n[key] = n[key].filter((s) => {
                if (s.type !== "VariableDeclaration") return true;
                s.declarations = s.declarations.filter((d) => !(d.init === null && d.id.type === "Identifier" && isNew(d.id.name)));
                return s.declarations.length > 0;
            });
        }
        for (const key of ["init", "left"]) {
            const s = n[key];
            if ((n.type === "ForStatement" || n.type === "ForInStatement") && s && s.type === "VariableDeclaration") {
                if (n.type === "ForStatement") {
                    s.declarations = s.declarations.filter((d) => !(d.init === null && d.id.type === "Identifier" && isNew(d.id.name)));
                    if (s.declarations.length === 0) n[key] = null;
                }
            }
        }
    });
}

const BODY_KEYS = {
    IfStatement: ["consequent", "alternate"],
    ForStatement: ["body"],
    ForInStatement: ["body"],
    ForOfStatement: ["body"],
    WhileStatement: ["body"],
    DoWhileStatement: ["body"],
    WithStatement: ["body"],
};

/**
 * Statement bodies of control statements always become blocks: Babel and SWC
 * add or drop braces around a single statement in different places
 * (`if(a)if(b)c()` → SWC `if(a){if(b)c()}`; Babel wraps some loop bodies it
 * rewrites). `{s}` ≡ `s` there (a labeled body is left alone).
 */
function ensureBlocks(ast) {
    visit(ast, (n) => {
        for (const key of BODY_KEYS[n.type] || []) {
            const b = n[key];
            if (b && b.type !== "BlockStatement") n[key] = {type: "BlockStatement", body: [b], start: b.start, end: b.end};
        }
    });
}

/**
 * Babel's `scope.push` declares a temp of an IIFE as an extra trailing
 * parameter (`(function(e,t,_ref){…})(a,b)`), Rust as a `var`; both are
 * `undefined` on entry, so new-named parameters are dropped like declarators.
 */
function dropTempParams(ast, isNew) {
    visit(ast, (n) => {
        if (/^(FunctionDeclaration|FunctionExpression|ArrowFunctionExpression)$/.test(n.type)) {
            while (n.params.length && n.params.at(-1).type === "Identifier" && isNew(n.params.at(-1).name)) n.params.pop();
        }
    });
}

/**
 * SWC's fixer (`ignore_return_value`/`ignore_padding_value`) rewrites
 * sequences: nested sequences are flattened, a non-final `void x` becomes `x`,
 * non-final function/arrow/literal elements are dropped, one being kept as
 * padding when the sequence would otherwise collapse (`(0,a.b)()`):
 * `(r=0,null,t=null)` → `(r=0,t=null)`. Same rule here, on both sides.
 */
const PURE = new Set(["FunctionExpression", "ArrowFunctionExpression", "Literal"]);
function dropSequenceLiterals(ast) {
    const flat = (e) => (e.type === "SequenceExpression" ? e.expressions.flatMap(flat) : [e]);
    visit(ast, (n) => {
        if (n.type !== "SequenceExpression") return;
        const all = n.expressions.flatMap(flat);
        const last = all.at(-1);
        const init = all.slice(0, -1).map((e) => {
            while (e.type === "UnaryExpression" && e.operator === "void") e = e.argument;
            return e;
        }).flatMap(flat);
        const kept = init.filter((e) => !PURE.has(e.type));
        if (kept.length === 0 && init.length > 0) kept.push(init[0]);
        n.expressions = [...kept, last];
    });
}

/**
 * normalize(output, input, sourceType, runtime) → string.
 * `input` is the source the output was produced from (its identifier names are kept);
 * `runtime` the name of the runtime global (option `runtimeName`), kept too.
 */
function normalize(output, input, sourceType = "script", runtime = RUNTIME) {
    const inputNames = identifierNames(parse(input, sourceType));
    const ast = parse(output, sourceType);
    const isNew = (name) => name !== runtime && !inputNames.has(name);
    dropTempDeclarators(ast, isNew);
    dropTempParams(ast, isNew);
    dropSequenceLiterals(ast);
    ensureBlocks(ast);
    const occurrences = [];
    const seen = new Set();
    visit(ast, (n, parent, key) => {
        if (n.type === "Literal" && !n.regex) {
            delete n.raw;
        }
        if (n.type === "ExpressionStatement") delete n.directive;
        if (seen.has(n)) return;
        if (isNameIdentifier(n, parent, key) && isNew(n.name)) {
            seen.add(n);
            occurrences.push(n);
        }
    });
    occurrences.sort((a, b) => a.start - b.start);
    const map = new Map();
    for (const n of occurrences) {
        if (!map.has(n.name)) map.set(n.name, `$t${map.size + 1}`);
        n.name = map.get(n.name);
    }
    // Labels are not covered by isNameIdentifier's parent check above (they are
    // Identifier nodes too), so they are renamed the same way.
    return astring.generate(ast, {comments: false});
}

module.exports = {normalize, parse, visit, forEachChild, RUNTIME};
