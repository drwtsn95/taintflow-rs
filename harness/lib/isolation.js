"use strict";
// Robustness check of the option `helperSuffix` (classic scripts): the output's
// top-level bindings are the source's or carry the suffix, and renaming lost no
// reference.
//
// - `topLevelNames(ast)`: the names a script declares in its top-level scope (function
//   and class declarations and `let`/`const` of top-level statements, `var`s anywhere
//   outside functions, functions declared in blocks outside functions), with the kinds
//   of their declarations.
// - `undeclared(ast)`: names referenced but declared nowhere in the program (by name,
//   scopes ignored). A reference the renaming missed is such a name in the output with
//   the suffix and not in the output without it (unless a nested binding of the same
//   name hides it, which this check does not see).
const {visit} = require("./normalize.js");

function patternNames(p, out) {
    if (!p) return;
    switch (p.type) {
        case "Identifier": out.push(p.name); break;
        case "ObjectPattern": for (const q of p.properties) patternNames(q.type === "RestElement" ? q.argument : q.value, out); break;
        case "ArrayPattern": for (const e of p.elements) patternNames(e, out); break;
        case "RestElement": patternNames(p.argument, out); break;
        case "AssignmentPattern": patternNames(p.left, out); break;
    }
}

const FUNCTION = /^(FunctionDeclaration|FunctionExpression|ArrowFunctionExpression|ClassDeclaration|ClassExpression)$/;

/** → Map name → Set of kinds (`function`, `class`, `var`, `let`, `const`). */
function topLevelNames(ast) {
    const names = new Map();
    const add = (name, kind) => {
        if (!names.has(name)) names.set(name, new Set());
        names.get(name).add(kind);
    };
    const nestedVars = (n) => {
        if (!n || typeof n.type !== "string") return;
        // A function declared in a block: a `var` of the script in sloppy mode (Annex B).
        if (n.type === "FunctionDeclaration") add(n.id.name, "block-function");
        if (FUNCTION.test(n.type)) return;
        if (n.type === "VariableDeclaration") {
            if (n.kind === "var") {
                const out = [];
                for (const d of n.declarations) patternNames(d.id, out);
                for (const x of out) add(x, "var");
            }
            for (const d of n.declarations) nestedVars(d.init);
            return;
        }
        for (const key of Object.keys(n)) {
            if (key === "loc" || key === "range") continue;
            const v = n[key];
            if (Array.isArray(v)) v.forEach(nestedVars);
            else if (v && typeof v.type === "string") nestedVars(v);
        }
    };
    for (const s of ast.body) {
        if (s.type === "FunctionDeclaration") add(s.id.name, "function");
        else if (s.type === "ClassDeclaration") add(s.id.name, "class");
        else if (s.type === "VariableDeclaration" && s.kind !== "var") {
            const out = [];
            for (const d of s.declarations) patternNames(d.id, out);
            for (const x of out) add(x, s.kind);
        } else nestedVars(s);
    }
    return names;
}

/** Names of the bindings of every scope of `ast`. */
function declaredNames(ast) {
    return scan(ast).declared;
}

/** Names referenced but declared nowhere. */
function undeclared(ast) {
    const {declared, referenced} = scan(ast);
    return new Set([...referenced].filter((x) => !declared.has(x)));
}

/** Identifier names declared anywhere (bindings of any scope) and referenced. */
function scan(ast) {
    const declared = new Set();
    const referenced = new Set();
    visit(ast, (n, parent, key) => {
        switch (n.type) {
            case "VariableDeclarator": { const o = []; patternNames(n.id, o); o.forEach((x) => declared.add(x)); break; }
            case "FunctionDeclaration": case "FunctionExpression": case "ArrowFunctionExpression": {
                if (n.id) declared.add(n.id.name);
                const o = []; n.params.forEach((p) => patternNames(p, o)); o.forEach((x) => declared.add(x));
                break;
            }
            case "ClassDeclaration": case "ClassExpression": if (n.id) declared.add(n.id.name); break;
            case "CatchClause": { const o = []; patternNames(n.param, o); o.forEach((x) => declared.add(x)); break; }
            case "Identifier": {
                if (parent && parent.type === "MemberExpression" && key === "property" && !parent.computed) break;
                if (parent && /^(Property|MethodDefinition|PropertyDefinition)$/.test(parent.type) && key === "key" && !parent.computed) break;
                if (parent && /^(LabeledStatement|BreakStatement|ContinueStatement)$/.test(parent.type)) break;
                referenced.add(n.name);
                break;
            }
        }
    });
    return {declared, referenced};
}

/**
 * Checks the output `withAst` (made with `suffix`) against the source (`sourceAst`, its
 * text `sourceText`) and the output `withoutAst` made with the same options but no
 * suffix. → null or {error, …}.
 */
function isolationCheck(sourceAst, withAst, withoutAst, suffix, sourceText = "") {
    const source = topLevelNames(sourceAst);
    const out = topLevelNames(withAst);
    // With `eval` in the text, hoisted block bindings of the source keep their names.
    const kept = sourceText.includes("eval") ? declaredNames(sourceAst) : new Set();
    const unsuffixed = [...out.keys()].filter((n) => !source.has(n) && !kept.has(n) && !n.endsWith(suffix));
    if (unsuffixed.length) return {error: "generated top-level binding without the suffix", names: unsuffixed.slice(0, 10)};
    // A top-level `let`/`const` of generated bindings only is a `var`.
    for (const s of withAst.body) {
        if (s.type === "VariableDeclaration" && s.kind !== "var" &&
            s.declarations.every((d) => d.id.type === "Identifier" && !source.has(d.id.name))) {
            return {error: `top-level ${s.kind} of generated bindings only`, names: s.declarations.map((d) => d.id.name)};
        }
    }
    const lost = [...source.keys()].filter((n) => !out.has(n) && topLevelNames(withoutAst).has(n));
    if (lost.length) return {error: "source top-level binding renamed", names: lost.slice(0, 10)};
    const before = undeclared(withoutAst);
    const missed = [...undeclared(withAst)].filter((n) => !before.has(n));
    if (missed.length) return {error: "reference not renamed", names: missed.slice(0, 10)};
    return null;
}

module.exports = {topLevelNames, declaredNames, undeclared, isolationCheck};
