"use strict";
// Robustness run: wherever the Babel reference instruments a unit, Rust must too: no throw,
// the output parses (acorn latest, same sourceType) and holds no post-ES5 syntax
// but the interception arrows. `--options <json>`: options for both sides. With
// `sourceMarkers`: markers well-formed, within the source, one per function of the source
// (that the output contains). With `coercionMethods`: the number of `coercionResult(` calls
// of both outputs (information only: a unit whose counts differ is listed, not failed;
// Rust drops some functions the reference keeps, see `droppedFunctions`). With
// `dynamicImport`: the number of references to the helper, the same way. With
// `helperSuffix`, a classic script's output is also checked against the output made
// without it (`lib/isolation.js`).
const acorn = require("acorn");
const {serve, runPool, cliArgs, selectUnits, isMainThread} = require("./lib/pool.js");
const {listUnits, loadUnit} = require("./lib/units.js");
const {cachedRef} = require("./lib/refcache.js");
const {rs} = require("./lib/rs.js");
const {es5Check, allowedBy} = require("./lib/es5check.js");
const {RUNTIME} = require("./lib/normalize.js");
const {moduleApi, lowerNamespaceExports} = require("./lib/modapi.js");
const {writeReport, sum} = require("./lib/report.js");
const {markersOf, markerLikeComments, expectedMarkers, droppedFunctions} = require("./reference/source-markers.js");
const {isolationCheck} = require("./lib/isolation.js");

const MARKER = "/* taintflow:transformed */";

function parseOut(code, sourceType) {
    return acorn.parse(code, {ecmaVersion: "latest", sourceType, allowHashBang: true});
}

function snippet(code, pos, r = 120) {
    return code.slice(Math.max(0, pos - r), pos + r);
}

/**
 * Source markers of Rust's output: well-formed (`/*tf:<scriptId>:<start>:<end>*\/`, within the
 * source) and exactly the ones the source must get (each once).
 */
function checkMarkers(code, source, sourceType, scriptId) {
    const all = markerLikeComments(code);
    const ms = markersOf(code);
    if (all.length !== ms.length) return {error: "ill-formed marker", samples: all.filter((c) => !/^\/\*tf:[^:*]*:\d+:\d+\*\/$/.test(c)).slice(0, 5)};
    const bad = ms.filter((m) => m.id !== scriptId || m.start > m.end || m.end > source.length);
    if (bad.length) return {error: "marker with another id or out of bounds", samples: bad.slice(0, 5)};
    let want;
    try {
        // Functions the output does not contain cannot have one.
        const dropped = droppedFunctions(source, sourceType);
        want = expectedMarkers(source, {sourceType, scriptId}).filter((k) => {
            const [s, e] = k.split(":").map(Number);
            return !dropped.some(([a, b]) => a <= s && e <= b);
        });
    } catch (e) {
        return {info: `markers not compared: ${e.message.slice(0, 200)}`};
    }
    const got = ms.map((m) => `${m.start}:${m.end}`).sort();
    if (want.join() !== got.join()) {
        const count = (xs) => xs.reduce((m, x) => m.set(x, (m.get(x) || 0) + 1), new Map());
        const [w, g] = [count(want), count(got)];
        const missing = [...w].filter(([k, n]) => (g.get(k) || 0) < n).map(([k]) => k);
        const extra = [...g].filter(([k, n]) => (w.get(k) || 0) < n).map(([k]) => k);
        const text = (k) => { const [s, e] = k.split(":").map(Number); return source.slice(s, Math.min(e, s + 80)); };
        return {error: "markers differ from the source's functions", want: want.length, got: got.length,
            missing: missing.slice(0, 5).map((k) => [k, text(k)]), extra: extra.slice(0, 5).map((k) => [k, text(k)])};
    }
    return {};
}

function checkRs(r, sourceType, source, runtime, options = {}) {
    if (!r.ok) return {error: `${r.errorCode}: ${r.error}`};
    if (!r.code.replace(/^#!.*\n/, "").startsWith(MARKER)) return {error: "no marker at the start"};
    let ast;
    try {
        ast = parseOut(r.code, sourceType);
    } catch (e) {
        return {error: `output does not parse: ${e.message}`, snippet: e.pos !== undefined ? snippet(r.code, e.pos) : undefined};
    }
    if (sourceType === "module") {
        // Import/export names and sources are module API: equal to the input's.
        let inputAst;
        try {
            inputAst = parseOut(source, "module");
        } catch (e) {
            // Reported as a failure of this unit rather than a harness crash.
            return {error: `input does not parse with acorn (module API not compared): ${e.message}`};
        }
        const want = lowerNamespaceExports(moduleApi(inputAst));
        const got = lowerNamespaceExports(moduleApi(ast));
        if (JSON.stringify(want) !== JSON.stringify(got)) {
            return {error: "module API differs", missing: want.filter((x) => !got.includes(x)).slice(0, 10),
                extra: got.filter((x) => !want.includes(x)).slice(0, 10)};
        }
    }
    if (options.sourceMarkers) {
        const m = checkMarkers(r.code, source, sourceType, options.sourceMarkers.scriptId);
        if (m.error) return m;
    }
    const c = es5Check(ast, runtime, allowedBy(options));
    if (Object.keys(c.forbidden).length) {
        return {error: "post-ES5 syntax", forbidden: c.forbidden, samples: c.samples.map((s) => ({...s, code: snippet(r.code, s.start)})), info: c.info};
    }
    return {info: c.info, ast};
}

/** `helperSuffix` on a classic script: null or {error, …} (see `lib/isolation.js`). */
function checkIsolation(source, ast, options, id) {
    let sourceAst;
    try {
        sourceAst = parseOut(source, "script");
    } catch (e) {
        return null;
    }
    const {helperSuffix, ...rest} = options;
    const without = rs(source, {...rest, sourceType: "script", filename: id, sourceMap: false});
    if (!without.ok) return {error: `without helperSuffix: ${without.errorCode}: ${without.error}`};
    return isolationCheck(sourceAst, ast, parseOut(without.code, "script"), helperSuffix, source);
}

/** `{ref, rs}` counts of `.coercionResult(` calls when they differ. */
function coercionCounts(refCode, rsCode) {
    const n = (code) => code.split(".coercionResult(").length - 1;
    const [a, b] = [n(refCode), n(rsCode)];
    return a === b ? undefined : {ref: a, rs: b};
}

/** `{ref, rs}` counts of references to the dynamic-import helper when they differ. */
function helperCounts(helper, refCode, rsCode) {
    const re = new RegExp(`(?<![\\w$])${helper.replace(/\$/g, "\\$")}(?![\\w$])`, "g");
    const n = (code) => (code.match(re) || []).length;
    const [a, b] = [n(refCode), n(rsCode)];
    return a === b ? undefined : {ref: a, rs: b};
}

function task(meta, {options}) {
    const runtime = options.runtimeName ?? RUNTIME;
    const allow = allowedBy(options);
    const {id, source, sourceType} = loadUnit(meta);
    const ref = cachedRef("full", source, {sourceType, filename: id, options});
    let refError = ref.ok ? null : ref.error;
    let refInfo;
    if (ref.ok) {
        try {
            refInfo = es5Check(parseOut(ref.code, sourceType), runtime, allow).info;
        } catch (e) {
            refError = `Babel output does not parse: ${e.message}`;
        }
    }
    const r = rs(source, {...options, sourceType, filename: id, sourceMap: true});
    const c = checkRs(r, sourceType, source, runtime, options);
    if (!c.error && options.helperSuffix != null && sourceType === "script") {
        const e = checkIsolation(source, c.ast, options, id);
        if (e) Object.assign(c, e);
    }
    delete c.ast;
    const base = {id, sourceType, size: source.length, refMs: ref.ms, rsMs: r.ms};
    // Post-ES5 syntax Rust leaves that Babel does not (information only).
    const extraInfo = c.info ? Object.fromEntries(Object.entries(c.info).filter(([k, v]) => v > ((refInfo || {})[k] || 0))) : undefined;
    if (refError === null) {
        if (c.error) return {...base, status: "fail", ...c, info: undefined};
        const coercion = options.coercionMethods ? coercionCounts(ref.code, r.code) : undefined;
        const dynImport = options.dynamicImport ? helperCounts(options.dynamicImport.helper, ref.code, r.code) : undefined;
        return {...base, status: "pass", extraInfo: extraInfo && Object.keys(extraInfo).length ? extraInfo : undefined, coercion, dynImport};
    }
    if (c.error) return {...base, status: "both-fail", refError, rsError: c.error};
    return {...base, status: "better", refError};
}

async function main() {
    const args = cliArgs();
    const metas = selectUnits(listUnits().units, args);
    const t0 = Date.now();
    const results = await runPool(__filename, metas, {jobs: args.jobs, timeoutMs: args.timeoutMs, data: {options: args.options}});
    results.forEach((r, i) => { if (r.harnessError) r.id = metas[i].id; });
    const by = (s) => results.filter((r) => r.status === s);
    const ok = by("pass");
    const extra = ok.filter((r) => r.extraInfo);
    const summary = {
        options: args.options,
        units: results.length,
        refOk: ok.length + by("fail").length,
        pass: ok.length,
        fail: by("fail").length,
        better: by("better").length,
        bothFail: by("both-fail").length,
        harnessErrors: results.filter((r) => r.harnessError).length,
        coercionCountsDiffer: args.options.coercionMethods ? ok.filter((r) => r.coercion).length : undefined,
        dynamicImportCountsDiffer: args.options.dynamicImport ? ok.filter((r) => r.dynImport).length : undefined,
        refMs: Math.round(sum(results.map((r) => r.refMs))),
        rsMs: Math.round(sum(results.map((r) => r.rsMs))),
        wallS: (Date.now() - t0) / 1e3,
    };
    const tally = (rs, key) => rs.reduce((m, r) => (Object.entries(r[key] || {}).forEach(([k]) => (m[k] = (m[k] || 0) + 1)), m), {});
    const report = {
        summary,
        failures: by("fail"),
        better: by("better"),
        bothFail: by("both-fail"),
        // units where Rust output keeps more of some post-ES5 syntax than Babel's (not a failure)
        extraInfo: {byKind: tally(extra, "extraInfo"), units: extra.map((r) => ({id: r.id, extraInfo: r.extraInfo}))},
        harnessErrors: results.filter((r) => r.harnessError),
        coercionCountsDiffer: ok.filter((r) => r.coercion).map((r) => ({id: r.id, ...r.coercion})),
        dynamicImportCountsDiffer: ok.filter((r) => r.dynImport).map((r) => ({id: r.id, ...r.dynImport})),
        timings: results.filter((r) => r.status).map((r) => ({id: r.id, size: r.size, refMs: r.refMs, rsMs: r.rsMs})),
    };
    console.log(JSON.stringify(summary, null, 2));
    console.log("extraInfo by kind:", JSON.stringify(report.extraInfo.byKind));
    console.log("report:", writeReport("robustness", report));
    process.exitCode = summary.fail || summary.harnessErrors ? 1 : 0;
}

if (isMainThread) main();
else serve(task);
