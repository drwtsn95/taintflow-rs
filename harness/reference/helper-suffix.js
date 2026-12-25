"use strict";
// `helperSuffix`: isolation of generated top-level bindings (classic scripts only).
//
// 1. `recordTopLevel(into, all)`, a plugin run before any other (on `Program` enter of
//    the first traversal), records the names of the program-scope bindings of the source
//    (of all its bindings if its text contains `eval`).
// 2. `isolatePlugins(top, suffix)` → [before, after], run around the assignment
//    transform and the taintflow plugin in the instrumentation traversal:
//    - `before` (on `Program` enter, on the lowered program): every program-scope
//      binding whose name is not in `top` (inlined helpers, lowering temporaries,
//      block-scoped bindings hoisted to the program scope) is renamed, at the
//      declaration and every identifier that resolves to the binding (what Babel's
//      `scope.rename` does, in one traversal for all of them). A program-level
//      `let`/`const` whose declarators are all identifiers renamed this way becomes
//      `var` (the same script may run twice in one scope).
//    - `after` (on `Program` exit): the assignment transform's temporaries declared at
//      the program level are renamed too. They are uids, unique in the whole program,
//      so every identifier of that name (keys and labels aside) is one of theirs; a walk
//      of the plain AST renames them without the scope analysis of the much larger
//      instrumented program.
//    The new name is `<name><suffix>`, or `<name><n><suffix>` (n = 2, 3, …) when an
//    identifier of the program already has that name or it is a reserved word.
const babel = require("@babel/core");

const t = babel.types;

/**
 * A plugin that adds the names of the program-scope bindings of the source to `into`;
 * with `all` true (the source text contains `eval`), the names of its bindings in every
 * scope: code a direct `eval` runs may name a block binding that lowering hoists to the
 * program scope, so those keep their names too.
 */
function recordTopLevel(into, all) {
    return () => ({
        name: "record-top-level",
        visitor: {
            Program(p) {
                for (const name of Object.keys(p.scope.bindings)) into.add(name);
                if (all) {
                    p.traverse({
                        Scope(q) {
                            for (const name of Object.keys(q.scope.bindings)) into.add(name);
                        },
                    });
                }
            },
        },
    });
}

function validSuffix(suffix) {
    return typeof suffix === "string" && suffix.length > 0 && t.isValidIdentifier("a" + suffix, false);
}

/** Keywords and reserved words (strict mode included), `eval`, `arguments`. */
function reserved(name) {
    return !t.isValidIdentifier(name, true) || name === "eval" || name === "arguments";
}

/** Whether identifier `node` (at `key` of `parent`) names a binding or a reference (not a key or a label). */
function isName(parent, key) {
    if ((t.isMemberExpression(parent) || t.isOptionalMemberExpression(parent)) && key === "property") return parent.computed;
    if ((t.isObjectProperty(parent) || t.isObjectMethod(parent) || t.isClassMethod(parent) || t.isClassProperty(parent) ||
        t.isClassAccessorProperty(parent)) && key === "key") return parent.computed;
    return !(t.isLabeledStatement(parent) || t.isBreakStatement(parent) || t.isContinueStatement(parent) || t.isMetaProperty(parent));
}

/** Calls `fn(node, parent, key)` for every node of the plain AST `node`. */
function walk(node, fn, parent = null, key = null) {
    fn(node, parent, key);
    for (const k of t.VISITOR_KEYS[node.type] || []) {
        const v = node[k];
        if (Array.isArray(v)) {
            for (const c of v) if (c && typeof c.type === "string") walk(c, fn, node, k);
        } else if (v && typeof v.type === "string") walk(v, fn, node, k);
    }
}

function isolatePlugins(top, suffix) {
    const used = new Set();
    const renamed = new Set();
    const fresh = (name) => {
        for (let n = 1; ; n++) {
            const to = n === 1 ? name + suffix : `${name}${n}${suffix}`;
            if (!used.has(to) && !reserved(to)) {
                used.add(to);
                renamed.add(to);
                return to;
            }
        }
    };
    const before = () => ({
        name: "isolate-helpers",
        visitor: {
            Program(p) {
                p.scope.crawl();
                walk(p.node, (n) => { if (n.type === "Identifier") used.add(n.name); });
                const plan = new Map();
                for (const name of Object.keys(p.scope.bindings)) {
                    if (!top.has(name)) plan.set(name, fresh(name));
                }
                if (plan.size === 0) return;
                const bindings = new Map([...plan.keys()].map((n) => [n, p.scope.getBinding(n)]));
                p.traverse({
                    Identifier(q) {
                        const to = plan.get(q.node.name);
                        if (to === undefined || !isName(q.parent, q.key) || q.scope.getBinding(q.node.name) !== bindings.get(q.node.name)) return;
                        if (q.parentPath.isObjectProperty({shorthand: true}) && q.key === "value") q.parent.shorthand = false;
                        q.node.name = to;
                    },
                });
                for (const s of p.node.body) {
                    if (t.isVariableDeclaration(s) && s.kind !== "var" &&
                        s.declarations.every((d) => t.isIdentifier(d.id) && renamed.has(d.id.name))) {
                        s.kind = "var";
                    }
                }
            },
        },
    });
    const after = () => ({
        name: "isolate-temporaries",
        visitor: {
            Program: {
                exit(p) {
                    const plan = new Map();
                    for (const s of p.node.body) {
                        if (!t.isVariableDeclaration(s, {kind: "var"})) continue;
                        for (const d of s.declarations) {
                            const name = t.isIdentifier(d.id) && d.init === null ? d.id.name : null;
                            if (name && !top.has(name) && !renamed.has(name) && !plan.has(name)) plan.set(name, fresh(name));
                        }
                    }
                    if (plan.size === 0) return;
                    walk(p.node, (n, parent, key) => {
                        if (n.type === "Identifier" && plan.has(n.name) && isName(parent, key)) n.name = plan.get(n.name);
                    });
                },
            },
        },
    });
    return [before, after];
}

module.exports = {recordTopLevel, isolatePlugins, validSuffix};
