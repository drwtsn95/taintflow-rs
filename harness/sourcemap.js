"use strict";
// Sourcemap run: sourcemaps. On units where Babel and Rust outputs hold the same number of
// `taintflow.intercept(`, the k-th `type:"CallExpression"` of each output must map
// (source-map, originalPositionFor, GREATEST_LOWER_BOUND) to the same original line.
const sm = require("source-map");
const {serve, runPool, cliArgs, selectUnits, isMainThread} = require("./lib/pool.js");
const {listUnits, loadUnit} = require("./lib/units.js");
const {cachedRef} = require("./lib/refcache.js");
const {rs} = require("./lib/rs.js");
const {writeReport, sum} = require("./lib/report.js");

const PROBE = 'type:"CallExpression"';
const MAX_EXAMPLES_PER_UNIT = 3;

function count(code, s) {
    let n = 0, i = -1;
    while ((i = code.indexOf(s, i + 1)) >= 0) n++;
    return n;
}

/** Generated {line (1-based), column (0-based)} of every PROBE occurrence. */
function probes(code) {
    const out = [];
    let line = 1, lineStart = 0, nl = code.indexOf("\n"), i = -1;
    while ((i = code.indexOf(PROBE, i + 1)) >= 0) {
        while (nl >= 0 && nl < i) {
            line++;
            lineStart = nl + 1;
            nl = code.indexOf("\n", nl + 1);
        }
        out.push({line, column: i - lineStart});
    }
    return out;
}

async function originals(code, map) {
    const c = await new sm.SourceMapConsumer(typeof map === "string" ? JSON.parse(map) : map);
    try {
        return probes(code).map((p) => {
            const o = c.originalPositionFor({...p, bias: sm.SourceMapConsumer.GREATEST_LOWER_BOUND});
            return {gen: p, line: o.line, column: o.column};
        });
    } finally {
        c.destroy();
    }
}

function lineText(source, line, column) {
    if (line == null) return null;
    const l = source.split("\n")[line - 1] || "";
    return l.length > 160 ? l.slice(Math.max(0, column - 60), column + 100) : l;
}

async function task(meta) {
    const {id, source, sourceType} = loadUnit(meta);
    const ref = cachedRef("full", source, {sourceType, filename: id});
    if (!ref.ok) return {id, status: "skip", reason: "Babel failed"};
    const r = rs(source, {sourceType, filename: id, sourceMap: true});
    if (!r.ok) return {id, status: "skip", reason: "Rust failed"};
    const nRef = count(ref.code, "taintflow.intercept("), nRs = count(r.code, "taintflow.intercept(");
    if (nRef !== nRs) return {id, status: "skip", reason: "intercept counts differ", nRef, nRs};
    const a = await originals(ref.code, ref.map);
    const b = await originals(r.code, r.map);
    if (a.length !== b.length) return {id, status: "skip", reason: "CallExpression counts differ", nRef: a.length, nRs: b.length};
    let match = 0, nullBoth = 0;
    const mismatches = [];
    for (let k = 0; k < a.length; k++) {
        if (a[k].line === b[k].line) {
            match++;
            if (a[k].line == null) nullBoth++;
        } else if (mismatches.length < MAX_EXAMPLES_PER_UNIT) {
            mismatches.push({k, ref: {line: a[k].line, column: a[k].column, text: lineText(source, a[k].line, a[k].column)},
                rs: {line: b[k].line, column: b[k].column, text: lineText(source, b[k].line, b[k].column)}});
        }
    }
    return {id, status: "compared", probes: a.length, match, nullBoth, mismatch: a.length - match, mismatches,
        multiline: source.includes("\n")};
}

async function main() {
    const args = cliArgs();
    const metas = selectUnits(listUnits().units, args);
    const t0 = Date.now();
    const results = await runPool(__filename, metas, {jobs: args.jobs});
    results.forEach((r, i) => { if (r.harnessError) r.id = metas[i].id; });
    const cmp = results.filter((r) => r.status === "compared");
    const probesN = sum(cmp.map((r) => r.probes)), matchN = sum(cmp.map((r) => r.match));
    const skipped = results.filter((r) => r.status === "skip");
    const skipReasons = skipped.reduce((m, r) => ((m[r.reason] = (m[r.reason] || 0) + 1), m), {});
    const summary = {
        units: results.length,
        compared: cmp.length,
        skipped: skipReasons,
        probes: probesN,
        match: matchN,
        nullBoth: sum(cmp.map((r) => r.nullBoth)),
        mismatch: probesN - matchN,
        matchRate: probesN ? matchN / probesN : 1,
        unitsWithMismatch: cmp.filter((r) => r.mismatch).length,
        harnessErrors: results.filter((r) => r.harnessError).length,
        wallS: (Date.now() - t0) / 1e3,
    };
    const report = {
        summary,
        mismatchUnits: cmp.filter((r) => r.mismatch).sort((x, y) => y.mismatch - x.mismatch)
            .map(({id, probes, mismatch, mismatches}) => ({id, probes, mismatch, mismatches})),
        skippedUnits: skipped,
        harnessErrors: results.filter((r) => r.harnessError),
    };
    console.log(JSON.stringify(summary, null, 2));
    console.log("report:", writeReport("sourcemap", report));
    process.exitCode = summary.matchRate < 0.99 || summary.harnessErrors ? 1 : 0;
}

if (isMainThread) main();
else serve(task);
