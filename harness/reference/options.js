"use strict";
// Options of the reference pipeline, with the names and meaning of the Rust options.
//
// The plugin in `taintflow-babel-plugin-transform-v0.0.0.tgz` takes no options. Each option
// below is implemented here, on top of that plugin, as described next to it.
// `pipelineFor(options)` → {pre, taintflow: <plugin>, taintflowItem(source, sourceType), parserOpts,
// envExclude: [<preset-env plugin>], lowering: [<plugin run with preset-env>],
// helperSuffix: <string or undefined>}; the
// item is the plugin, or `[plugin, pluginOptions]` when an option needs the source;
// `parserOpts` are Babel's parser options for the source (`undefined`: the defaults). Options the reference does not implement
// throw (`referenceOptions`), so that a run never compares against a reference that
// ignored them.
const path = require("node:path");
const babel = require("@babel/core");
const {sourceMarkersPlugin} = require("./source-markers.js");
const {coercionMethodsPlugin, isCoercionCallee} = require("./coercion-methods.js");
const {dynamicImportPlugin} = require("./dynamic-import.js");
const {validSuffix} = require("./helper-suffix.js");

const PLUGIN_DIR = path.dirname(require.resolve("@taintflow/babel-plugin-transform/package.json"));
const DEFAULT_RUNTIME = "taintflow";

// Keys that only affect the Rust side's output format or lowering switch.
const RUST_ONLY = new Set(["sourceMap", "wrapTryCatch", "_lowering"]);

const IMPLEMENTED = new Set([
    // Instrumentation options.
    "runtimeName",
    "strictDescriptions",
    "directEval",
    "strictContext",
    "assignLocation",
    "classicScript",
    "forIn",
    // Lowering options.
    "lowering",
    // Pre-pass options.
    "sourceMarkers",
    "coercionMethods",
    "dynamicImport",
    // Post-pass options.
    "helperSuffix",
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
    const strict = o.strictDescriptions ?? false;
    if (typeof strict !== "boolean") throw new Error(`reference: invalid strictDescriptions ${JSON.stringify(strict)}`);
    const directEval = o.directEval ?? false;
    if (typeof directEval !== "boolean") throw new Error(`reference: invalid directEval ${JSON.stringify(directEval)}`);
    const strictContext = o.strictContext ?? false;
    if (typeof strictContext !== "boolean") throw new Error(`reference: invalid strictContext ${JSON.stringify(strictContext)}`);
    const assignLocation = o.assignLocation ?? false;
    if (typeof assignLocation !== "boolean") throw new Error(`reference: invalid assignLocation ${JSON.stringify(assignLocation)}`);
    const classicScript = o.classicScript ?? false;
    if (typeof classicScript !== "boolean") throw new Error(`reference: invalid classicScript ${JSON.stringify(classicScript)}`);
    const forIn = o.forIn ?? false;
    if (typeof forIn !== "boolean") throw new Error(`reference: invalid forIn ${JSON.stringify(forIn)}`);
    // Lowering options.
    const {envExclude, lowering} = loweringFor(o.lowering);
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
    // Post-pass options (`helper-suffix.js`).
    const helperSuffix = o.helperSuffix ?? undefined;
    if (helperSuffix !== undefined && !validSuffix(helperSuffix)) {
        throw new Error(`reference: invalid helperSuffix ${JSON.stringify(helperSuffix)}`);
    }
    // Source options.
    const plugin = taintflowPlugin(runtimeName, coercion, strict, directEval, assignLocation, forIn, classicScript);
    // The strict parts of the source, for both options that depend on them.
    const taintflowItem = (source, sourceType) => strict || directEval
        ? [plugin, {strictCode: strictCode(source, sourceType, strictContext)}] : plugin;
    // `strictContext`: the source is parsed as strict code, so what only sloppy code
    // allows is a syntax error.
    const parserOpts = strictContext ? {strictMode: true} : undefined;
    return {pre, taintflow: plugin, taintflowItem, parserOpts, envExclude, lowering, helperSuffix};
}

// ---- lowering ----
//
// `lowering: {exclude: [names]}`: preset-env's own `exclude` (`transform-<name>`). With
// `block-scoping` excluded, generator and async function bodies are still block scoped
// (`generator-body-scoping.js`, run with preset-env, before its plugins in the same
// traversal).

// Names implemented (as on the Rust side; another name throws).
const EXCLUDABLE = new Set(["block-scoping", "function-name", "reserved-words"]);

function loweringFor(lowering) {
    const exclude = lowering?.exclude ?? [];
    if ((lowering !== undefined && (typeof lowering !== "object" || Array.isArray(lowering))) || !Array.isArray(exclude)) {
        throw new Error(`reference: invalid lowering ${JSON.stringify(lowering)}`);
    }
    for (const n of exclude) {
        if (!EXCLUDABLE.has(n)) throw new Error(`reference: lowering.exclude ${JSON.stringify(n)} is not implemented`);
    }
    const names = [...new Set(exclude)].sort();
    return {
        envExclude: names.map((n) => `transform-${n}`),
        lowering: names.includes("block-scoping") ? [require("./generator-body-scoping.js")] : [],
    };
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

function taintflowPlugin(runtimeName, coercion = false, strict = false, directEval = false, assignLocation = false,
    forIn = false, classicScript = false) {
    // With `runtimeName`, the runtime-member exemption covers the coercion calls.
    const coercionOnly = runtimeName === undefined && coercion;
    const key = JSON.stringify([runtimeName ?? null, coercionOnly, strict, directEval, assignLocation, forIn, classicScript]);
    let p = variants.get(key);
    if (!p) {
        if (runtimeName !== undefined) p = exempting(loadRenamed(runtimeName), runtimeName);
        // A separate instance (Babel normalises the visitor of the shared one in place).
        else if (coercionOnly) p = exempting(loadRenamed(DEFAULT_RUNTIME), DEFAULT_RUNTIME, {members: false});
        else p = require("@taintflow/babel-plugin-transform").default;
        if (strict) p = strictDescribing(p);
        if (directEval) p = directEvaling(p, runtimeName ?? DEFAULT_RUNTIME);
        if (assignLocation) p = assignLocationing(p, runtimeName ?? DEFAULT_RUNTIME, classicScript);
        if (forIn) p = forInning(p, runtimeName ?? DEFAULT_RUNTIME, assignLocation, classicScript);
        variants.set(key, p);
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

// ---- strictDescriptions ----
//
// In strict code, the description of a member expression, and of a `delete`, gets a last
// property `strict: true`. Strict code is decided on the source, as ECMAScript defines it:
// module code; a script with a "use strict" directive; a function (method, getter,
// setter, arrow with a block body) whose body has one; everything inside a class
// (heritage, computed keys, methods, fields, static blocks). The plugin runs on the
// lowered program, where classes are gone and code may have moved, so `strictCode`
// records the strict source ranges first. A node of the lowered program is strict if
// the nearest node at or above it that has a source position lies entirely in such a
// range, or
// if it is strict by the lowered program itself (inside a function with a directive,
// e.g. the strict wrapper function of a lowered class).
//
// Strictness read off the lowered program alone (Babel's `path.isInStrictMode()`) would
// miss the parts of a class that lowering moves out of that wrapper (heritage, computed
// keys, static fields and blocks); those are strict in the original, so they are strict
// here.

const t = babel.types;

function isUseStrict(directives) {
    return directives.some((d) => d.value.value === "use strict");
}

/**
 * {program, ranges: [[start, end], …] sorted and disjoint} of the source. `strictContext`:
 * the program runs in a strict context (strict as a whole, as if it began with "use strict").
 */
function strictCode(source, sourceType, strictContext = false) {
    if (strictContext) return {program: true, ranges: []};
    const ast = babel.parseSync(source, {sourceType, babelrc: false, configFile: false});
    if (sourceType === "module" || isUseStrict(ast.program.directives)) return {program: true, ranges: []};
    const ranges = [];
    babel.traverse(ast, {
        Class(path) {
            ranges.push([path.node.start, path.node.end]);
            path.skip();
        },
        Function(path) {
            const {node} = path;
            if (node.body.type !== "BlockStatement" || !isUseStrict(node.body.directives)) return;
            // The computed key of an object member is evaluated outside its function.
            const start = node.type === "ObjectMethod" ? node.key.end : node.start;
            ranges.push([Math.max(start, node.start), node.end]);
            path.skip();
        },
    });
    ranges.sort((a, b) => a[0] - b[0]);
    return {program: false, ranges};
}

/** Whether `[start, end]` lies entirely inside one of the ranges. */
function inRanges(ranges, start, end) {
    let lo = 0, hi = ranges.length;
    while (lo < hi) {
        const mid = (lo + hi) >> 1;
        if (ranges[mid][0] <= start) lo = mid + 1;
        else hi = mid;
    }
    return lo > 0 && end <= ranges[lo - 1][1];
}

/**
 * Strict by the lowered program itself: inside a class, or inside a function with a
 * directive (the strict wrapper of a lowered class). Like `path.isInStrictMode()`, but a
 * computed key of an object member is not inside the member's function.
 */
function inStrictScope(path) {
    for (let p = path; p.parentPath; p = p.parentPath) {
        const parent = p.parentPath;
        if (parent.isClass()) return true;
        if (parent.isFunction() && p.key !== "key" && t.isBlockStatement(parent.node.body) &&
            isUseStrict(parent.node.body.directives)) return true;
    }
    return false;
}

function isStrict(path, code) {
    if (code.program || inStrictScope(path)) return true;
    // Program-level code without a position (helpers) is as strict as the program.
    for (let p = path; p && !p.isProgram(); p = p.parentPath) {
        // `loc` rather than `start`/`end`: clones made by the lowering keep only `loc`.
        // Entirely inside: `function () { "use strict" }.call(x)` starts in a
        // strict range but is not strict code.
        const start = p.node.loc?.start.index ?? p.node.start;
        const end = p.node.loc?.end.index ?? p.node.end;
        if (typeof start === "number" && typeof end === "number") return inRanges(code.ranges, start, end);
    }
    return false;
}

/** `plugin` with `strict: true` added to the descriptions of strict members and deletes. */
function strictDescribing(plugin) {
    const addStrict = (path) => {
        // `RT.intercept({…}).value`
        const n = path.node;
        const desc = t.isMemberExpression(n) && t.isCallExpression(n.object) && n.object.arguments[0];
        if (!t.isObjectExpression(desc)) return;
        desc.properties.push(t.objectProperty(t.identifier("strict"), t.booleanLiteral(true)));
    };
    return (api, opts, dirname) => {
        const p = plugin(api, opts, dirname);
        const visitor = {...p.visitor};
        const wrap = (key, applies) => {
            const v = visitor[key];
            const exit = typeof v === "function" ? v : v.exit;
            if (typeof v !== "object" || v.enter || !exit) throw new Error(`reference: unexpected visitor shape for ${key}`);
            visitor[key] = {exit(path, state) {
                const code = state.opts.strictCode;
                if (!code) throw new Error("reference: strictDescriptions without strictCode");
                const before = path.node;
                const strict = applies(before) && isStrict(path, code);
                exit.call(this, path, state);
                if (strict && path.node !== before) addStrict(path);
            }};
        };
        wrap("MemberExpression", () => true);
        wrap("UnaryExpression", (node) => node.operator === "delete");
        return {...p, visitor};
    };
}

// ---- directEval ----
//
// A direct eval is a call whose callee is the identifier `eval` with no binding in scope
// (`path.scope.getBinding`; Babel drops parentheses, so `(eval)(x)` is one too). It is
// not intercepted, which would make it an indirect eval: on exit, after its arguments
// were instrumented, its arguments become the arguments of `<runtime>.prepareEval(…)`,
// the single argument of the call (`eval(a, b)` → `eval(__rt.prepareEval(a, b))`).
// `eval()` is kept as it is. The node is changed in place, so the new call is not
// visited. In strict code (decided as for `strictDescriptions`, from the `strictCode`
// option, which the item passes with `directEval` too) the function is
// `<runtime>.prepareEvalStrict`. Optional calls (`OptionalCallExpression`, lowered by preset-env into a call
// of `(0, eval)`), `(0, eval)(x)`, members named `eval` and a bound `eval` are ordinary
// calls.

function isDirectEval(path) {
    return t.isIdentifier(path.node.callee, {name: "eval"}) && !path.scope.getBinding("eval");
}

/** `plugin` with direct evals kept direct, their argument prepared by the runtime. */
function directEvaling(plugin, runtimeName) {
    return (api, opts, dirname) => {
        const p = plugin(api, opts, dirname);
        const visitor = {...p.visitor};
        const v = visitor.CallExpression;
        const exit = typeof v === "function" ? v : v.exit;
        if (typeof v !== "object" || v.enter || !exit) throw new Error("reference: unexpected visitor shape for CallExpression");
        visitor.CallExpression = {exit(path, state) {
            if (!isDirectEval(path)) return exit.call(this, path, state);
            const {node} = path;
            if (node.arguments.length === 0) return;
            const code = state.opts.strictCode;
            if (!code) throw new Error("reference: directEval without strictCode");
            const name = isStrict(path, code) ? "prepareEvalStrict" : "prepareEval";
            const prepare = t.memberExpression(t.identifier(runtimeName), t.identifier(name));
            node.arguments = [t.callExpression(prepare, node.arguments)];
        }};
        return {...p, visitor};
    };
}

// ---- assignLocation ----
//
// An assignment `location = v` whose target is the identifier `location` with no binding
// in scope (`path.scope.getBinding`) becomes `<runtime>.assignLocation(v)`, on exit, after
// `v` was instrumented. The assignments plugin runs in the same traversal and has already
// turned `location op= x` into `location = location op x`. The node is changed in place
// into the call, so it is not visited again (nor intercepted as a call). A bound
// `location`, member targets (intercepted by the plugin), patterns, updates and `for…in`
// heads are left alone.
//
// With `classicScript` (a real classic script of a page; not eval code, function bodies or
// modules parsed as scripts, where it is a binding) a top-level `var location` declares
// nothing new in a browser (the global object's own `location` is unforgeable), so a
// program-scope `var` binding counts as the global too, unless each of its declarations is inside a `catch (location)` (whose
// `var` assigns the parameter). A `VariableDeclaration` visitor turns, on exit,
// `var …, location = v, …` into the other declarators as `var` statements and
// `<runtime>.assignLocation(v);` in their order (a declarator without initializer is
// dropped), spliced into the statement list, or in a block where a single statement
// stands; in a `for (var location = v; …)` init only when every declarator is `location`.
// A top-level function, class, `let` or `const` named `location` is a binding (a browser
// refuses to run such a script).

function inCatchOfLocation(path) {
    return !!path.findParent((p) => p.isCatchClause() && t.isIdentifier(p.node.param, {name: "location"}));
}

function isGlobalLocation(scope, classicScript) {
    const b = scope.getBinding("location");
    if (!b) return true;
    if (!classicScript) return false;
    const program = scope.getProgramParent();
    if (b.kind !== "var" || b.scope !== program || program.path.node.sourceType !== "script") return false;
    return [b.path, ...b.constantViolations].some((p) => p.isVariableDeclarator() && !inCatchOfLocation(p));
}

function isLocationAssign(path, classicScript) {
    const {node} = path;
    return node.operator === "=" && t.isIdentifier(node.left, {name: "location"}) && isGlobalLocation(path.scope, classicScript);
}

/** The parts of `var …, location = v, …` (`location` the global), or null. */
function splitLocationDecl(path, runtimeName, classicScript) {
    const {node} = path;
    if (node.kind !== "var") return null;
    const global = (d) => t.isIdentifier(d.id, {name: "location"}) && isGlobalLocation(path.scope, classicScript);
    if (!node.declarations.some(global)) return null;
    const out = [];
    let run = [];
    for (const d of node.declarations) {
        if (!global(d)) { run.push(d); continue; }
        if (run.length) out.push(t.variableDeclaration("var", run));
        run = [];
        if (d.init) out.push(t.expressionStatement(locationCall(runtimeName, d.init)));
    }
    if (run.length) out.push(t.variableDeclaration("var", run));
    return out;
}

const locationCall = (runtimeName, value) =>
    t.callExpression(t.memberExpression(t.identifier(runtimeName), t.identifier("assignLocation")), [value]);

/** Replaces `node` by `replacement` in place (not visited). */
function become(node, replacement) {
    for (const k of Object.keys(node)) delete node[k];
    Object.assign(node, replacement);
}

/** `plugin` with assignments to the global `location` made through the runtime. */
function assignLocationing(plugin, runtimeName, classicScript) {
    return (api, opts, dirname) => {
        const p = plugin(api, opts, dirname);
        if (p.visitor.AssignmentExpression) throw new Error("reference: unexpected AssignmentExpression visitor in the plugin");
        if (p.visitor.VariableDeclaration) throw new Error("reference: unexpected VariableDeclaration visitor in the plugin");
        const visitor = {...p.visitor, VariableDeclaration: {exit(path) {
            const {parentPath, node} = path;
            if ((parentPath.isForInStatement() || parentPath.isForOfStatement()) && path.key === "left") return;
            if (parentPath.isForStatement() && path.key === "init") {
                if (!node.declarations.every((d) => t.isIdentifier(d.id, {name: "location"}))) return;
                const parts = splitLocationDecl(path, runtimeName, classicScript);
                if (!parts) return;
                const exprs = parts.map((s) => s.expression);
                if (exprs.length === 0) parentPath.node.init = null;
                else become(node, exprs.length === 1 ? exprs[0] : t.sequenceExpression(exprs));
                return;
            }
            const parts = splitLocationDecl(path, runtimeName, classicScript);
            if (!parts) return;
            if (Array.isArray(path.container)) {
                path.container.splice(path.key, 1, ...parts);
            } else {
                become(node, t.blockStatement(parts));
            }
        }}, AssignmentExpression: {exit(path) {
            if (!isLocationAssign(path, classicScript)) return;
            const {node} = path;
            const value = node.right;
            delete node.operator;
            delete node.left;
            delete node.right;
            Object.assign(node, locationCall(runtimeName, value));
        }}};
        return {...p, visitor};
    };
}

// ---- forIn ----
//
// A `ForInStatement` visitor is added. On exit (RIGHT and BODY already instrumented), the
// loop, with its labels, becomes
//     { const $o = RIGHT; LABELS for (const $k in <runtime>.forInObject($o)) { LEFT = <runtime>.forInKey($o, $k); BODY } }
// `$o`, `$k` from `path.scope.generateUidIdentifier` (`_tfForInObject`, `_tfForInKey`,
// then numbered). A declaration head keeps its kind (`var k = <runtime>.forInKey(…)`); the
// initializer of an Annex B `for (var k = init in o)` is kept ahead of `$o` as
// `var k = init;`, so it is evaluated first, as before. Any other head is the target of an
// assignment statement; with `assignLocation`, the global `location` (no binding) goes
// through `<runtime>.assignLocation`, as an assignment to it would. For a `let`/`const`
// head, `let <names>;` of the head's names that RIGHT mentions follows `$o`, so RIGHT
// still sees them in their temporal dead zone. BODY is the block it is,
// or is put in one (an empty statement becomes `{}`). The outermost label's node (or the
// loop's) is changed in place into the block, so nothing generated is visited.

/** Names of identifiers in `node` (not member property names or object keys). */
function mentioned(node, out = new Set()) {
    if (!node || typeof node.type !== "string") return out;
    if (t.isIdentifier(node)) out.add(node.name);
    for (const [k, v] of Object.entries(node)) {
        if (k === "loc" || k === "start" || k === "end" || k === "extra") continue;
        if ((t.isMemberExpression(node) && k === "property" && !node.computed) ||
            ((t.isObjectProperty(node) || t.isObjectMethod(node)) && k === "key" && !node.computed)) continue;
        if (Array.isArray(v)) v.forEach((x) => mentioned(x, out));
        else if (v && typeof v.type === "string") mentioned(v, out);
    }
    return out;
}

function isForInObjectCall(node, runtimeName) {
    return t.isCallExpression(node) && t.isMemberExpression(node.callee) &&
        t.isIdentifier(node.callee.object, {name: runtimeName}) && t.isIdentifier(node.callee.property, {name: "forInObject"});
}

/** `plugin` with for-in loops enumerating the object a wrapper stands for. */
function forInning(plugin, runtimeName, assignLocation, classicScript) {
    const rt = (name, args) => t.callExpression(t.memberExpression(t.identifier(runtimeName), t.identifier(name)), args);
    return (api, opts, dirname) => {
        const p = plugin(api, opts, dirname);
        if (p.visitor.ForInStatement) throw new Error("reference: unexpected ForInStatement visitor in the plugin");
        const visitor = {...p.visitor, ForInStatement: {exit(path) {
            const {node} = path;
            if (isForInObjectCall(node.right, runtimeName)) return;
            let top = path;
            while (top.parentPath.isLabeledStatement()) top = top.parentPath;
            const obj = path.scope.generateUidIdentifier("tfForInObject");
            const key = path.scope.generateUidIdentifier("tfForInKey");
            const value = rt("forInKey", [t.cloneNode(obj), t.cloneNode(key)]);
            const prologue = [];
            let left;
            const left0 = node.left;
            if (assignLocation && t.isVariableDeclaration(left0) && left0.kind === "var" &&
                t.isIdentifier(left0.declarations[0].id, {name: "location"}) && isGlobalLocation(path.scope, classicScript)) {
                // `for (var location in o)`: the head declares nothing new.
                const [d] = left0.declarations;
                if (d.init) prologue.push(t.expressionStatement(rt("assignLocation", [d.init])));
                node.left = d.id;
            }
            if (t.isVariableDeclaration(node.left)) {
                const [d] = node.left.declarations;
                if (d.init) prologue.push(t.variableDeclaration(node.left.kind, [t.variableDeclarator(t.cloneNode(d.id), d.init)]));
                left = t.variableDeclaration(node.left.kind, [t.variableDeclarator(d.id, value)]);
            } else if (assignLocation && t.isIdentifier(node.left, {name: "location"}) && isGlobalLocation(path.scope, classicScript)) {
                left = t.expressionStatement(rt("assignLocation", [value]));
            } else {
                left = t.expressionStatement(t.assignmentExpression("=", node.left, value));
            }
            const body = t.isBlockStatement(node.body) ? node.body
                : t.isEmptyStatement(node.body) ? t.blockStatement([]) : t.blockStatement([node.body]);
            const right = node.right;
            // A `let`/`const` head: RIGHT sees its bindings in their temporal dead zone
            // (`for (let k in k)` throws); a `let` of the names RIGHT mentions follows `$o`.
            const tdz = [];
            if (t.isVariableDeclaration(node.left) && node.left.kind !== "var") {
                const used = mentioned(right);
                for (const d of node.left.declarations) {
                    for (const name of Object.keys(t.getBindingIdentifiers(d.id))) if (used.has(name)) tdz.push(name);
                }
            }
            const tdzDecl = tdz.length ? [t.variableDeclaration("let", tdz.map((n) => t.variableDeclarator(t.identifier(n))))] : [];
            node.left = t.variableDeclaration("const", [t.variableDeclarator(key)]);
            node.right = rt("forInObject", [t.cloneNode(obj)]);
            node.body = t.blockStatement([left, body]);
            const outer = top.node;
            const loop = {...outer};
            for (const k of Object.keys(outer)) delete outer[k];
            Object.assign(outer, t.blockStatement([...prologue, t.variableDeclaration("const", [t.variableDeclarator(obj, right)]), ...tdzDecl, loop]));
        }}};
        return {...p, visitor};
    };
}

module.exports = {pipelineFor, referenceOptions, strictCode, DEFAULT_RUNTIME};
