"use strict";
// Coercion methods (option `coercionMethods: true`), written for this harness from the
// description of the option (README, "Pre-passes"): a Babel plugin that runs before
// preset-env, as one sub-traversal of the program at `Program` enter (after the source
// markers, whose plugin comes first).
//
// A coercion method is a function expression, arrow or method that is the value of the key
// `toString`, `valueOf`, `toJSON` (identifier or string; computed only as a string literal) or
// `[Symbol.toPrimitive]`: an object method (kind `method`) or object property value, a class
// method (kind `method`, static or not) or class property value, or the right side of `=` to
// such a member (`o.toString = function () {}`). Each `return <arg>` of its own body (not of
// nested functions) becomes `return <rt>.coercionResult(<arg>)`; the expression body of an
// arrow becomes `<rt>.coercionResult(<body>)` (a leading comment of the body, the source
// marker, stays on it, inside the call). Nothing is done when the program is already
// transformed. The generated calls are not instrumented (options.js).
const babel = require("@babel/core");
const t = babel.types;

const TRANSFORMED = " taintflow:transformed ";
const NAMES = new Set(["toString", "valueOf", "toJSON"]);
const COERCION_RESULT = "coercionResult";

function isTransformed(program) {
    return program.body.some((s) => (s.leadingComments || []).some((c) => c.value === TRANSFORMED));
}

function isToPrimitive(n) {
    return t.isMemberExpression(n, {computed: false}) && t.isIdentifier(n.object, {name: "Symbol"}) &&
        t.isIdentifier(n.property, {name: "toPrimitive"});
}

/** Whether the key `key` (computed or not) names a coercion method. */
function isCoercionKey(key, computed) {
    if (computed) return (t.isStringLiteral(key) && NAMES.has(key.value)) || isToPrimitive(key);
    return (t.isIdentifier(key) && NAMES.has(key.name)) || (t.isStringLiteral(key) && NAMES.has(key.value));
}

function coercionMethodsPlugin(runtimeName) {
    const wrap = (arg) => t.callExpression(t.memberExpression(t.identifier(runtimeName), t.identifier(COERCION_RESULT)), [arg]);
    return () => ({
        name: "taintflow-reference-coercion-methods",
        visitor: {
            Program(path) {
                if (isTransformed(path.node)) return;
                const done = new WeakSet();
                /** Rewrites the function at `fp` (once). */
                const rewrite = (fp) => {
                    if (done.has(fp.node)) return;
                    done.add(fp.node);
                    if (fp.isArrowFunctionExpression() && !t.isBlockStatement(fp.node.body)) {
                        // Set directly: `replaceWith` would move the body's comments to the call.
                        fp.node.body = wrap(fp.node.body);
                        return;
                    }
                    fp.get("body").traverse({
                        Function(p) {
                            p.skip();
                        },
                        ReturnStatement(r) {
                            if (r.node.argument && !done.has(r.node)) {
                                done.add(r.node);
                                r.node.argument = wrap(r.node.argument);
                            }
                        },
                    });
                };
                const value = (vp) => {
                    if (vp.isFunctionExpression() || vp.isArrowFunctionExpression()) rewrite(vp);
                };
                path.traverse({
                    ObjectMethod(p) {
                        if (p.node.kind === "method" && isCoercionKey(p.node.key, p.node.computed)) rewrite(p);
                    },
                    ClassMethod(p) {
                        if (p.node.kind === "method" && isCoercionKey(p.node.key, p.node.computed)) rewrite(p);
                    },
                    ObjectProperty(p) {
                        if (isCoercionKey(p.node.key, p.node.computed)) value(p.get("value"));
                    },
                    ClassProperty(p) {
                        if (p.node.value && isCoercionKey(p.node.key, p.node.computed)) value(p.get("value"));
                    },
                    AssignmentExpression(p) {
                        const left = p.node.left;
                        if (p.node.operator === "=" && t.isMemberExpression(left) && isCoercionKey(left.property, left.computed)) {
                            value(p.get("right"));
                        }
                    },
                });
            },
        },
    });
}

/** `<name>.coercionResult` (the callee of a generated call). */
function isCoercionCallee(node, name) {
    return t.isMemberExpression(node, {computed: false}) && t.isIdentifier(node.object, {name}) &&
        t.isIdentifier(node.property, {name: COERCION_RESULT});
}

module.exports = {coercionMethodsPlugin, isCoercionCallee, COERCION_RESULT};
