"use strict";
// Source markers (option `sourceMarkers: {scriptId}`), written for this harness from the
// description of the option (README, "Pre-passes"): a Babel plugin that runs first, as one
// sub-traversal of the original program at `Program` enter, before any other plugin changes
// the code.
//
// - A class without a constructor first gets the default one written out:
//   `constructor() { void 0 }`, or `constructor(...args) { super(...args) }` when it extends.
// - Every function (declaration, expression, arrow, object/class method, getter, setter,
//   constructor) gets the block comment `tf:<scriptId>:<start>:<end>` first in its body: a
//   leading comment of the first directive or statement, the inner comment of an empty
//   body, a leading comment of the expression of an arrow with an expression body.
//   `<start>:<end>` is the function's range in the source (UTF-16 offsets: JS string
//   indices), i.e. the text `Function.prototype.toString` returns: for a static method, the
//   text after `static`; for a constructor, the class's range.
// - Nothing is done when the program is already transformed (a top-level statement with the
//   leading comment ` taintflow:transformed `).
//
// `markersOf(code)` lists the markers of an output; `expectedMarkers(source, …)` the markers
// a source must get (this pass alone, without printing).
const babel = require("@babel/core");
const t = babel.types;

const TRANSFORMED = " taintflow:transformed ";
const SCRIPT_ID = /^[A-Za-z0-9_-]{1,64}$/;

function checkScriptId(id) {
    if (!(typeof id === "string" && SCRIPT_ID.test(id))) {
        throw new Error(`reference: invalid sourceMarkers.scriptId ${JSON.stringify(id)}`);
    }
}

/** Offset of the first token at or after `i` in `src` (white space and comments skipped). */
function nextToken(src, i) {
    for (;;) {
        const ws = /^[\s\uFEFF]*/.exec(src.slice(i, i + 1e4))[0].length;
        i += ws;
        if (src.startsWith("/*", i)) {
            const e = src.indexOf("*/", i + 2);
            i = e < 0 ? src.length : e + 2;
        } else if (src.startsWith("//", i)) {
            const m = /[\n\r\u2028\u2029]/.exec(src.slice(i));
            i = m ? i + m.index : src.length;
        } else if (ws === 0) {
            return i;
        }
    }
}

function defaultConstructor(derived) {
    if (!derived) {
        return t.classMethod("constructor", t.identifier("constructor"), [],
            t.blockStatement([t.expressionStatement(t.unaryExpression("void", t.numericLiteral(0)))]));
    }
    return t.classMethod("constructor", t.identifier("constructor"), [t.restElement(t.identifier("args"))],
        t.blockStatement([t.expressionStatement(t.callExpression(t.super(), [t.spreadElement(t.identifier("args"))]))]));
}

function isTransformed(program) {
    return program.body.some((s) => (s.leadingComments || []).some((c) => c.value === TRANSFORMED));
}

/** [start, end] of the text of the function at `path` in `src`. */
function range(path, src) {
    const n = path.node;
    if (t.isClassMethod(n, {kind: "constructor"})) {
        const cls = path.parentPath.parentPath.node;
        return [cls.start, cls.end];
    }
    if ((t.isClassMethod(n) || t.isClassPrivateMethod(n)) && n.static) {
        return [nextToken(src, n.start + "static".length), n.end];
    }
    return [n.start, n.end];
}

function addMarker(path, text) {
    const n = path.node;
    if (t.isArrowFunctionExpression(n) && !t.isBlockStatement(n.body)) {
        t.addComment(n.body, "leading", text);
        return;
    }
    const body = n.body;
    if (body.directives && body.directives.length) t.addComment(body.directives[0], "leading", text);
    else if (body.body.length) t.addComment(body.body[0], "leading", text);
    else t.addComment(body, "inner", text);
}

/** The plugin; `src` is the source text (the file's `code`). */
function sourceMarkersPlugin(scriptId) {
    checkScriptId(scriptId);
    return () => ({
        name: "taintflow-reference-source-markers",
        visitor: {
            Program(path, state) {
                if (isTransformed(path.node)) return;
                const src = state.file.code;
                const seen = new WeakSet();
                path.traverse({
                    Class(p) {
                        const body = p.node.body.body;
                        if (!body.some((m) => t.isClassMethod(m, {kind: "constructor"}))) {
                            p.get("body").unshiftContainer("body", defaultConstructor(!!p.node.superClass));
                        }
                    },
                    Function(p) {
                        if (seen.has(p.node)) return;
                        seen.add(p.node);
                        const [s, e] = range(p, src);
                        addMarker(p, `tf:${scriptId}:${s}:${e}`);
                    },
                });
            },
        },
    });
}

const MARKER_RE = /\/\*(tf:[^:*]*:\d+:\d+)\*\//g;

/** The markers of `code` as `[{id, start, end}]`, in order. */
function markersOf(code) {
    return [...code.matchAll(MARKER_RE)].map((m) => {
        const [, id, start, end] = m[1].split(":");
        return {id, start: Number(start), end: Number(end)};
    });
}

/** Every `/*tf:` comment of `code` (also ill-formed ones). */
function markerLikeComments(code) {
    return [...code.matchAll(/\/\*tf:([^*]|\*(?!\/))*\*\//g)].map((m) => m[0]);
}

/** The markers `source` must get, as sorted `"start:end"` strings. */
function expectedMarkers(source, {sourceType, scriptId}) {
    const ast = babel.parseSync(source, {sourceType, babelrc: false, configFile: false});
    // Already transformed: no new markers, its own are kept.
    if (isTransformed(ast.program)) return markersOf(source).map((m) => `${m.start}:${m.end}`).sort();
    const out = [];
    babel.traverse(ast, {
        Class(p) {
            if (!p.node.body.body.some((m) => t.isClassMethod(m, {kind: "constructor"}))) {
                out.push(`${p.node.start}:${p.node.end}`);
            }
        },
        Function(p) {
            out.push(range(p, source).join(":"));
        },
    });
    void scriptId;
    return out.sort();
}

/**
 * Ranges of the source's functions that the Rust output does not contain at all, so they
 * cannot carry a marker: non-final function elements of a sequence, which SWC's fixer drops as
 * unused values (`dropSequenceLiterals` in lib/normalize.js; arrows are kept), and class methods that a later
 * member with the same (non-computed) key, kind and placement replaces, which class lowering
 * drops. The functions inside them go with them.
 */
function droppedFunctions(source, sourceType = "script") {
    const acorn = require("acorn");
    const walk = require("acorn-walk");
    const out = [];
    let ast;
    try {
        ast = acorn.parse(source, {ecmaVersion: "latest", sourceType, allowHashBang: true});
    } catch {
        return out;
    }
    walk.full(ast, (n) => {
        if (n.type === "SequenceExpression") {
            for (let e of n.expressions.slice(0, -1)) {
                while (e.type === "UnaryExpression" && e.operator === "void") e = e.argument;
                if (e.type === "FunctionExpression") out.push([e.start, e.end]);
            }
        }
        if (n.type === "ClassBody") {
            const key = (m) => m.type === "MethodDefinition" && !m.computed && m.kind === "method" &&
                (m.key.type === "Identifier" ? m.key.name : m.key.type === "Literal" ? String(m.key.value) : null);
            n.body.forEach((m, i) => {
                const k = key(m);
                if (k !== null && k !== false && n.body.slice(i + 1).some((l) => key(l) === k && l.static === m.static)) {
                    out.push([m.start, m.end]);
                }
            });
        }
    });
    return out;
}

module.exports = {sourceMarkersPlugin, markersOf, markerLikeComments, expectedMarkers, droppedFunctions, checkScriptId};
