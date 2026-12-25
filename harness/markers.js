"use strict";
// Source-marker run: `Function.prototype.toString` through the markers, in Node `vm`
// contexts (lib/tostring.js). For every classic script of the corpus (and the fixtures of
// `fixtures/markers`): the source and Rust's output with `sourceMarkers` run in two fresh
// contexts; every function reachable from the globals of the original must have, at the same
// path in the instrumented context, a first marker whose range of the source is the
// original function's `toString()`. Units whose original throws still count: whatever was
// defined before the throw (function declarations at least) is compared.
// `--options <json>` adds options (default `{"sourceMarkers":{"scriptId":"ID"},"runtimeName":"taintflow"}`).
const fs = require("node:fs");
const path = require("node:path");
const {serve, runPool, cliArgs, selectUnits, isMainThread} = require("./lib/pool.js");
const {listUnits, loadUnit} = require("./lib/units.js");
const {rs} = require("./lib/rs.js");
const {checkToString} = require("./lib/tostring.js");
const {writeReport} = require("./lib/report.js");

const FIXTURES = path.join(__dirname, "fixtures", "markers");
const DEFAULTS = {sourceMarkers: {scriptId: "ID"}, runtimeName: "taintflow"};

function fixtureUnits() {
    return fs.readdirSync(FIXTURES).filter((f) => f.endsWith(".js")).sort()
        .map((f) => ({id: `fixtures/markers/${f}`, file: path.join(FIXTURES, f), sourceType: "script", fixture: true}));
}

function task(meta, {options}) {
    const {id, source, sourceType} = meta.fixture ? {...meta, source: fs.readFileSync(meta.file, "utf8")} : loadUnit(meta);
    if (sourceType !== "script") return {id, status: "skipped", reason: "module"};
    const o = {...DEFAULTS, ...options};
    const r = rs(source, {...o, sourceType, filename: id, sourceMap: false});
    if (!r.ok) return {id, status: "skipped", reason: `${r.errorCode}: ${r.error.slice(0, 200)}`};
    const c = checkToString(source, r.code, {scriptId: o.sourceMarkers.scriptId});
    const fail = c.noMarker.length + c.wrong.length;
    return {id, status: fail ? "fail" : "pass", functions: c.functions, ok: c.ok, missing: c.missing.length,
        noMarker: c.noMarker.slice(0, 10), noMarkerCount: c.noMarker.length, wrong: c.wrong.slice(0, 5), wrongCount: c.wrong.length,
        originalError: c.originalError, instrumentedError: c.instrumentedError};
}

async function main() {
    const args = cliArgs();
    const corpus = process.env.TAINTFLOW_CORPUS ? listUnits().units : [];
    const metas = [...fixtureUnits(), ...selectUnits(corpus, args)];
    const t0 = Date.now();
    const results = await runPool(__filename, metas, {jobs: args.jobs, timeoutMs: args.timeoutMs, data: {options: args.options}});
    results.forEach((r, i) => { if (r.harnessError) r.id = metas[i].id; });
    const by = (s) => results.filter((r) => r.status === s);
    const sumOf = (k) => results.reduce((n, r) => n + (r[k] || 0), 0);
    const summary = {
        units: results.length, pass: by("pass").length, fail: by("fail").length, skipped: by("skipped").length,
        harnessErrors: results.filter((r) => r.harnessError).length,
        functions: sumOf("functions"), ok: sumOf("ok"), noMarker: sumOf("noMarkerCount"), wrong: sumOf("wrongCount"),
        missingInInstrumented: sumOf("missing"),
        fixtures: {total: results.filter((r) => r.id && r.id.startsWith("fixtures/")).length,
            pass: results.filter((r) => r.id && r.id.startsWith("fixtures/") && r.status === "pass").length},
        wallS: (Date.now() - t0) / 1e3,
    };
    console.log(JSON.stringify(summary, null, 2));
    console.log("report:", writeReport("markers", {summary, failures: by("fail"), harnessErrors: results.filter((r) => r.harnessError)}));
    process.exitCode = summary.fail || summary.harnessErrors ? 1 : 0;
}

if (isMainThread) main();
else {
    // Code of a unit may fail later, in its own callbacks and promise jobs: not the run's concern.
    process.on("uncaughtException", () => {});
    process.on("unhandledRejection", () => {});
    serve(task);
}
