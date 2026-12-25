"use strict";
// `Function.prototype.toString` check of source markers, in Node `vm` contexts: the original
// and the instrumented code each run in a fresh context (the instrumented one after the
// identity runtime of the addon's tests); every non-native function reachable from the
// globals (own properties, accessors, prototypes; top-level lexical bindings by name) of the
// original is looked up at the same path in the instrumented context. Its first marker
// `/*tf:<id>:<s>:<e>*/` must be there and `source.slice(s, e)` must equal the original
// function's `toString()`.
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const acorn = require("acorn");

const RUNTIME_FILE = path.join(__dirname, "..", "..", "crates", "taintflow-node", "__test__", "fixtures", "identity-runtime.js");
const MAX_FUNCTIONS = 20000;
const MAX_DEPTH = 6;

const QUIET = {log() {}, warn() {}, error() {}, info() {}, debug() {}};

function newContext() {
    return vm.createContext({console: QUIET});
}

/** Names of top-level declarations that are not properties of the global object. */
function lexicalNames(source) {
    let ast;
    try {
        ast = acorn.parse(source, {ecmaVersion: "latest", sourceType: "script", allowHashBang: true});
    } catch {
        return [];
    }
    const names = [];
    for (const s of ast.body) {
        if (s.type === "ClassDeclaration" && s.id) names.push(s.id.name);
        if (s.type === "VariableDeclaration" && s.kind !== "var") {
            for (const d of s.declarations) if (d.id.type === "Identifier") names.push(d.id.name);
        }
    }
    return names;
}

function run(ctx, code, timeout) {
    try {
        vm.runInContext(code, ctx, {timeout});
        return null;
    } catch (e) {
        return String(e && e.message || e).slice(0, 200);
    }
}

/** path → function, for the functions reachable from `roots` ([name, value]). */
function reachable(roots, builtins) {
    const out = new Map();
    const seen = new Set();
    const queue = roots.map(([k, v]) => [k, v, 0]);
    const toStr = Function.prototype.toString;
    while (queue.length && out.size < MAX_FUNCTIONS) {
        const [p, v, depth] = queue.shift();
        if ((typeof v !== "object" && typeof v !== "function") || v === null || seen.has(v) || builtins.has(v)) continue;
        seen.add(v);
        if (typeof v === "function") {
            let text;
            try {
                text = toStr.call(v);
            } catch {
                continue;
            }
            // Not native, not made at run time from a string (`new Function`: no source text).
            if (!/\{\s*\[native code\]\s*\}$/.test(text) && !/^(async )?function\*? anonymous\(/.test(text)) out.set(p, v);
        }
        if (depth >= MAX_DEPTH) continue;
        let keys;
        try {
            keys = Reflect.ownKeys(v);
        } catch {
            continue;
        }
        for (const k of keys) {
            if (typeof k !== "string" || k === "caller" || k === "arguments" || k === "constructor") continue;
            let d;
            try {
                d = Reflect.getOwnPropertyDescriptor(v, k);
            } catch {
                continue;
            }
            if (!d) continue;
            if ("value" in d) queue.push([`${p}.${k}`, d.value, depth + 1]);
            if (d.get) queue.push([`${p}.get ${k}`, d.get, depth + 1]);
            if (d.set) queue.push([`${p}.set ${k}`, d.set, depth + 1]);
        }
    }
    return out;
}

function lookup(ctx, p) {
    const [first, ...rest] = p.split(".");
    let v;
    try {
        v = vm.runInContext(`(function(){try{return ${first}}catch(e){return undefined}})()`, ctx);
    } catch {
        return undefined;
    }
    for (const k of rest) {
        if (v === null || v === undefined) return undefined;
        try {
            if (k.startsWith("get ")) v = Reflect.getOwnPropertyDescriptor(v, k.slice(4))?.get;
            else if (k.startsWith("set ")) v = Reflect.getOwnPropertyDescriptor(v, k.slice(4))?.set;
            else v = Reflect.getOwnPropertyDescriptor(v, k)?.value;
        } catch {
            return undefined;
        }
    }
    return v;
}

function roots(ctx, source, builtinNames) {
    const names = [...new Set([...Object.getOwnPropertyNames(vm.runInContext("globalThis", ctx))
        .filter((n) => !builtinNames.has(n)), ...lexicalNames(source)])];
    return names.map((n) => [n, lookup(ctx, n)]);
}

/**
 * → {functions, ok, missing: [paths without the function], noMarker: [...], wrong: [{path, want, got}],
 *    originalError, instrumentedError}
 */
function checkToString(source, instrumented, {scriptId, timeout = 2000} = {}) {
    const fresh = newContext();
    const builtinNames = new Set(Object.getOwnPropertyNames(vm.runInContext("globalThis", fresh)));
    builtinNames.add("taintflow");
    const builtins = new Set([QUIET, ...Object.values(QUIET)]);
    for (const n of builtinNames) {
        const v = lookup(fresh, n);
        if (v && (typeof v === "object" || typeof v === "function")) builtins.add(v);
    }
    const orig = newContext();
    const originalError = run(orig, source, timeout);
    const inst = newContext();
    run(inst, fs.readFileSync(RUNTIME_FILE, "utf8"), timeout);
    const instrumentedError = run(inst, instrumented, timeout);
    const origFns = reachable(roots(orig, source, builtinNames), builtins);
    const re = new RegExp(`/\\*tf:${scriptId}:(\\d+):(\\d+)\\*/`);
    const res = {functions: origFns.size, ok: 0, missing: [], noMarker: [], wrong: [], originalError, instrumentedError};
    const toStr = Function.prototype.toString;
    for (const [p, f] of origFns) {
        const g = lookup(inst, p);
        if (typeof g !== "function") {
            res.missing.push(p);
            continue;
        }
        const m = re.exec(toStr.call(g));
        if (!m) {
            res.noMarker.push(p);
            continue;
        }
        const want = toStr.call(f);
        const got = source.slice(Number(m[1]), Number(m[2]));
        if (got === want) res.ok++;
        else res.wrong.push({path: p, want: want.slice(0, 200), got: got.slice(0, 200)});
    }
    return res;
}

module.exports = {checkToString};
