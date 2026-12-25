"use strict";
// Options of the reference pipeline, with the names and meaning of the Rust options.
//
// The plugin in `taintflow-babel-plugin-transform-v0.0.0.tgz` takes no options. Each option
// below is implemented here, on top of that plugin, as described next to it.
// `pipelineFor(options)` → {taintflow: <plugin>}. Options the reference does not implement
// throw (`referenceOptions`), so that a run never compares against a reference that
// ignored them.
const path = require("node:path");
const babel = require("@babel/core");
const {sourceMarkersPlugin} = require("./source-markers.js");
const {coercionMethodsPlugin, isCoercionCallee} = require("./coercion-methods.js");
const {dynamicImportPlugin} = require("./dynamic-import.js");

const PLUGIN_DIR = path.dirname(require.resolve("@taintflow/babel-plugin-transform/package.json"));
const DEFAULT_RUNTIME = "taintflow";

// Keys that only affect the Rust side's output format or lowering switch.
const RUST_ONLY = new Set(["sourceMap", "wrapTryCatch", "_lowering"]);

const IMPLEMENTED = new Set([
    // Instrumentation options.
    "runtimeName",
    // Lowering options.
    // Pre-pass options.
    "sourceMarkers",
    "coercionMethods",
    "dynamicImport",
    // Post-pass options.
    // Source options.
]);

/**
 * The options that matter to the reference: `null`/`undefined` (the default) and the
 * Rust-only keys dropped. Throws for an option the reference does not implement.
 */
function referenceOptions(options) {
    const out = {};
    for (const [k, v] of Object.entries(options || {})) {
        if (v === null || v === undefined || RUST_ONLY.has(k)) continue;
        if (!IMPLEMENTED.has(k)) throw new Error(`reference: option ${k} is not implemented`);
        out[k] = v;
    }
    return out;
}

function pipelineFor(options) {
    const o = referenceOptions(options);
    // Instrumentation options.
    const runtimeName = o.runtimeName ?? undefined;
    if (runtimeName !== undefined && !(typeof runtimeName === "string" && babel.types.isValidIdentifier(runtimeName) &&
        !RESERVED_RUNTIME_NAMES.has(runtimeName))) {
        throw new Error(`reference: invalid runtimeName ${JSON.stringify(runtimeName)}`);
    }
    // Lowering options.
    // Pre-pass options (plugins that run before everything else, on the original program).
    const pre = [];
    if (o.sourceMarkers !== undefined) {
        if (o.sourceMarkers === null || typeof o.sourceMarkers !== "object") throw new Error("reference: sourceMarkers must be an object");
        pre.push(sourceMarkersPlugin(o.sourceMarkers.scriptId));
    }
    if (o.coercionMethods !== undefined && typeof o.coercionMethods !== "boolean") throw new Error("reference: coercionMethods must be a boolean");
    const coercion = o.coercionMethods === true;
    if (coercion) pre.push(coercionMethodsPlugin(runtimeName ?? DEFAULT_RUNTIME));
    // Main traversal, `CallExpression` enter (after the sub-traversals above).
    if (o.dynamicImport !== undefined) pre.push(dynamicImportPlugin(o.dynamicImport, runtimeName ?? DEFAULT_RUNTIME));
    // Post-pass options.
    // Source options.
    return {pre, taintflow: taintflowPlugin(runtimeName, coercion)};
}

// ---- runtimeName ----
//
// The plugin writes the runtime global in exactly four `@babel/template` sources
// (`taintflow.intercept(DESCRIPTION).value`, `new taintflow.Identifier(() => IDENTIFIER)`,
// `new taintflow.RValue(EXPRESSION)`, `taintflow.Flow.of(TARGET).release()`); nothing else
// in it produces that identifier. A copy of the plugin is loaded with `@babel/template`
// wrapped so that these sources name the runtime `runtimeName` instead (with an explicit
// placeholder list, so that an upper-case name such as `RT` is not taken for a
// placeholder). User code reaches the templates only through the placeholders, so a user
// identifier `taintflow` stays as it is.
//
// With the option given, members of the runtime object are not intercepted: a member
// expression whose object is an identifier named `runtimeName` (by name only), and
// a call or `new` whose callee is such a member (its arguments still are). Without the
// option the plugin is used as it is (no exemption).
//
// With `coercionMethods`, calls `<runtime>.coercionResult(…)` (and their callee) are not
// intercepted either, also without `runtimeName` (then only those of the runtime members).

// Identifiers that cannot hold the runtime (as on the Rust side).
const RESERVED_RUNTIME_NAMES = new Set(["arguments", "eval", "undefined", "NaN", "Infinity", "globalThis"]);

const PLACEHOLDERS = new Set(["DESCRIPTION", "IDENTIFIER", "EXPRESSION", "TARGET"]);
const variants = new Map();

function taintflowPlugin(runtimeName, coercion = false) {
    if (runtimeName === undefined) {
        if (!coercion) return require("@taintflow/babel-plugin-transform").default;
        let p = variants.get(null);
        if (!p) {
            // A separate instance (Babel normalises the visitor of the shared one in place).
            p = exempting(loadRenamed(DEFAULT_RUNTIME), DEFAULT_RUNTIME, {members: false});
            variants.set(null, p);
        }
        return p;
    }
    let p = variants.get(runtimeName);
    if (!p) {
        p = exempting(loadRenamed(runtimeName), runtimeName);
        variants.set(runtimeName, p);
    }
    return p;
}

/** A separate instance of the plugin whose templates use `name` for the runtime. */
function loadRenamed(name) {
    const inPlugin = (f) => f.startsWith(PLUGIN_DIR + path.sep);
    const saved = new Map(Object.entries(require.cache).filter(([f]) => inPlugin(f)));
    for (const f of saved.keys()) delete require.cache[f];
    const templateModule = require(require.resolve("@babel/template", {paths: [PLUGIN_DIR]}));
    const original = templateModule.default;
    let renamed = 0;
    templateModule.default = (code, opts) => {
        if (typeof code !== "string" || opts !== undefined) throw new Error("reference: unexpected template call in the plugin");
        const out = code.replace(/\btaintflow\./g, () => (renamed++, `${name}.`));
        return original(out, {placeholderPattern: false, placeholderWhitelist: PLACEHOLDERS});
    };
    let plugin;
    try {
        plugin = require("@taintflow/babel-plugin-transform").default;
    } finally {
        templateModule.default = original;
        for (const f of Object.keys(require.cache)) if (inPlugin(f)) delete require.cache[f];
        for (const [f, m] of saved) require.cache[f] = m;
    }
    if (renamed !== 4) throw new Error(`reference: expected 4 runtime templates in the plugin, found ${renamed}`);
    return plugin;
}

/**
 * `plugin` with members (and calls/`new` of members) of the runtime object left alone; with
 * `members: false` only calls `<name>.coercionResult(…)` and their callee.
 */
function exempting(plugin, name, {members = true} = {}) {
    const isRuntimeMember = members
        ? (node) => babel.types.isMemberExpression(node) && babel.types.isIdentifier(node.object, {name})
        : (node) => isCoercionCallee(node, name);
    return (api, opts, dirname) => {
        const p = plugin(api, opts, dirname);
        const visitor = {...p.visitor};
        const skip = (key, test) => {
            const v = visitor[key];
            const exit = typeof v === "function" ? v : v.exit;
            if (typeof v !== "object" || v.enter || !exit) throw new Error(`reference: unexpected visitor shape for ${key}`);
            visitor[key] = {exit(path, state) {
                if (!test(path)) exit.call(this, path, state);
            }};
        };
        if (members) {
            skip("MemberExpression", (path) => isRuntimeMember(path.node));
            skip("NewExpression", (path) => isRuntimeMember(path.node.callee));
        } else {
            skip("MemberExpression", (path) => isRuntimeMember(path.node) && path.parentPath.isCallExpression() &&
                path.parent.callee === path.node);
        }
        skip("CallExpression", (path) => isRuntimeMember(path.node.callee));
        return {...p, visitor};
    };
}

module.exports = {pipelineFor, referenceOptions, DEFAULT_RUNTIME};
