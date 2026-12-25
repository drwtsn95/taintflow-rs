"use strict";
// Dynamic import (option `dynamicImport: {helper, scriptUrl}`), written for this harness from
// the description of the option (README, "Pre-passes"): a Babel plugin whose
// `CallExpression` visitor (on enter) runs in the main traversal of the first transform,
// after the sub-traversals of the source markers and the coercion methods at `Program`
// enter and before preset-env's plugins for the same node.
//
// `import(spec[, opts])` becomes `helper(spec, opts, "<scriptUrl>")` in a script and
// `helper(spec, opts, import.meta.resolve)` in a module (by the program's `sourceType`; the
// resolver itself, not called),
// with `opts` the second argument as written or the identifier `undefined` when there is
// none; a spread argument throws, as the Rust side refuses it (Babel's own parser refuses it
// already). `replaceWith` keeps the comments of the call (a source marker) on the new call.
// The new call is then instrumented as any other. Applied also to a program that is
// already transformed (the plugin does not check the transformation marker).
const babel = require("@babel/core");
const t = babel.types;

// Identifiers that cannot name the helper (as on the Rust side, the same as for the runtime).
const RESERVED = new Set(["arguments", "eval", "undefined", "NaN", "Infinity", "globalThis"]);

function checkDynamicImport(o, runtimeName) {
    if (o === null || typeof o !== "object") throw new Error("reference: dynamicImport must be an object");
    const {helper, scriptUrl} = o;
    if (!(typeof helper === "string" && t.isValidIdentifier(helper) && !RESERVED.has(helper))) {
        throw new Error(`reference: invalid dynamicImport.helper ${JSON.stringify(helper)}`);
    }
    if (helper === runtimeName) throw new Error(`reference: dynamicImport.helper ${JSON.stringify(helper)} is the runtime name`);
    if (typeof scriptUrl !== "string") throw new Error("reference: dynamicImport.scriptUrl must be a string");
    return {helper, scriptUrl};
}

/** `runtimeName`: the runtime's name (the default one when the option is absent). */
function dynamicImportPlugin(options, runtimeName) {
    const {helper, scriptUrl} = checkDynamicImport(options, runtimeName);
    return () => ({
        name: "taintflow-reference-dynamic-import",
        visitor: {
            CallExpression(path, state) {
                if (!t.isImport(path.node.callee)) return;
                if (path.node.arguments.some((a) => t.isSpreadElement(a))) throw path.buildCodeFrameError("`import()` requires exactly one or two arguments");
                const [spec, opts] = path.node.arguments;
                const second = opts ?? t.identifier("undefined");
                const base = state.file.ast.program.sourceType === "module"
                    ? t.memberExpression(t.metaProperty(t.identifier("import"), t.identifier("meta")), t.identifier("resolve"))
                    : t.stringLiteral(scriptUrl);
                const args = [spec, second, base];
                path.replaceWith(t.callExpression(t.identifier(helper), args));
            },
        },
    });
}

module.exports = {dynamicImportPlugin, checkDynamicImport};
