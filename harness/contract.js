"use strict";
// Contract run: contract of the taintflow pass on already-ES5 input:
// normalize(refTaintOnly(src)) === normalize(rs(src, _lowering: "none")).
// `--options <json>`: options for both sides (e.g. `{"runtimeName":"__rt"}`).
const fs = require("node:fs");
const path = require("node:path");
const acorn = require("acorn");
const {serve, runPool, cliArgs, selectUnits, isMainThread} = require("./lib/pool.js");
const {listUnits, loadUnit} = require("./lib/units.js");
const {normalize, RUNTIME} = require("./lib/normalize.js");
const {cachedRef} = require("./lib/refcache.js");
const {rs} = require("./lib/rs.js");
const {writeReport, firstDiff, sum} = require("./lib/report.js");

const FIXTURES = path.join(__dirname, "fixtures", "contract");

function fixtureUnits() {
    return fs.readdirSync(FIXTURES).filter((f) => f.endsWith(".js")).sort()
        .map((f) => ({id: `fixtures/contract/${f}`, file: path.join(FIXTURES, f), sourceType: "script", fixture: true}));
}

function task(meta, {options}) {
    const runtime = options.runtimeName ?? RUNTIME;
    const {id, source, sourceType} = loadUnit(meta);
    if (sourceType !== "script") return {id, status: "not-es5", reason: "module"};
    try {
        acorn.parse(source, {ecmaVersion: 5, sourceType: "script"});
    } catch (e) {
        return {id, status: "not-es5", reason: e.message};
    }
    const ref = cachedRef("taintOnly", source, {sourceType, filename: id, options});
    const r = rs(source, {...options, sourceType, filename: id, sourceMap: false, _lowering: "none"});
    const base = {id, size: source.length, refMs: ref.ms, rsMs: r.ms};
    let nRef = null;
    if (ref.ok) {
        try {
            nRef = normalize(ref.code, source, sourceType, runtime);
        } catch (e) {
            ref.ok = false;
            ref.error = `Babel output does not parse: ${e.message}`;
        }
    }
    if (!r.ok) {
        return {...base, status: ref.ok ? "fail" : "both-fail", rsError: `${r.errorCode}: ${r.error}`, refError: ref.error};
    }
    let nRs;
    try {
        nRs = normalize(r.code, source, sourceType, runtime);
    } catch (e) {
        return {...base, status: ref.ok ? "fail" : "both-fail", rsError: `Rust output does not parse: ${e.message}`, refError: ref.error};
    }
    if (!ref.ok) return {...base, status: "better", refError: ref.error};
    if (nRef === nRs) return {...base, status: "pass"};
    return {...base, status: "fail", diff: firstDiff(nRef, nRs)};
}

async function main() {
    const args = cliArgs();
    const metas = selectUnits([...fixtureUnits(), ...listUnits().units], args);
    const t0 = Date.now();
    const results = await runPool(__filename, metas, {jobs: args.jobs, timeoutMs: args.timeoutMs, data: {options: args.options}});
    const by = (s) => results.filter((r) => r.status === s);
    const harness = results.filter((r) => r.harnessError).map((r, i) => r);
    const eligible = results.filter((r) => r.status && r.status !== "not-es5");
    const summary = {
        options: args.options,
        units: results.length,
        es5Units: eligible.length,
        notEs5: by("not-es5").length,
        pass: by("pass").length,
        fail: by("fail").length,
        better: by("better").length,
        bothFail: by("both-fail").length,
        harnessErrors: harness.length,
        fixtures: {total: results.filter((r) => r.id && r.id.startsWith("fixtures/")).length,
            pass: results.filter((r) => r.id && r.id.startsWith("fixtures/") && r.status === "pass").length},
        refMs: Math.round(sum(eligible.map((r) => r.refMs))),
        rsMs: Math.round(sum(eligible.map((r) => r.rsMs))),
        wallS: (Date.now() - t0) / 1e3,
    };
    const report = {
        summary,
        failures: by("fail"),
        better: by("better"),
        bothFail: by("both-fail"),
        harnessErrors: results.map((r, i) => r.harnessError ? {id: metas[i].id, error: r.harnessError} : null).filter(Boolean),
    };
    console.log(JSON.stringify(summary, null, 2));
    console.log("report:", writeReport("contract", report));
    process.exitCode = summary.fail || summary.harnessErrors || summary.fixtures.pass !== summary.fixtures.total ? 1 : 0;
}

if (isMainThread) main();
else serve(task);
