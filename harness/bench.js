"use strict";
// Benchmark: speed of the Rust addon (`transform`) vs the Babel reference (`refTransform`).
//
// Sets:
//   sites   every real-site bundle of the corpus (`$TAINTFLOW_SITES_RE`) (Babel: a size-stratified sample, see --babel-step)
//   bundle  perf/bundle-5mb/bundle.js
//   newfn   the 10 000 `new Function("a", "b", body)` scripts of perf/new-function-10k, as V8
//           reports them to the debugger (and instrumentation tools see them): `(function anonymous(a,b\n) {\n<body>\n})`
//
// Each implementation runs alone in one worker thread (single-threaded, big stack), one
// set at a time: 1 warm-up pass over the set, then --runs measured passes; a unit's time is
// the median of its measured passes. Output: total, p50, p95, max per set and the speedup;
// the JSON (out/bench-<label>.json) also keeps per-unit medians and sha256 of the Rust output
// (code + map) so that two builds can be checked for byte-identical output (--compare).
//
// BENCH_ADDON=<dir> benchmarks the addon in <dir> instead of crates/taintflow-node.
//
// usage: node bench.js [--impl rs|babel|both] [--sets sites,bundle,newfn] [--runs 3]
//                      [--babel-step 10] [--label name] [--filter regex]
//        node bench.js --compare out/bench-a.json out/bench-b.json [out/bench-babel.json]
const crypto = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");
const {serve, runPool, isMainThread} = require("./lib/pool.js");
const {listUnits, loadUnit, SITES_RE} = require("./lib/units.js");
const {writeReport, OUT_DIR} = require("./lib/report.js");

const SETS = ["sites", "bundle", "newfn"];

function args(argv = process.argv.slice(2)) {
    const o = {impl: "both", sets: SETS, runs: 3, babelStep: 10, label: null, filter: null, compare: null};
    for (let i = 0; i < argv.length; i++) {
        const a = argv[i];
        if (a === "--impl") o.impl = argv[++i];
        else if (a === "--sets") o.sets = argv[++i].split(",");
        else if (a === "--runs") o.runs = Number(argv[++i]);
        else if (a === "--babel-step") o.babelStep = Number(argv[++i]);
        else if (a === "--label") o.label = argv[++i];
        else if (a === "--filter") o.filter = argv[++i];
        else if (a === "--compare") o.compare = argv.slice(i + 1);
        else throw new Error(`unknown argument ${a}`);
        if (o.compare) break;
    }
    return o;
}

/** Unit metas of a set; `babelStep` > 1 picks every n-th unit by size (sites only). */
function setMetas(set, {filter, babelStep = 1} = {}) {
    if (set === "newfn") {
        const n = 10000;
        return Array.from({length: n}, (_, i) => ({id: `perf/new-function-10k#${i}`, newfn: i, size: 0}));
    }
    const all = listUnits().units;
    if (set === "bundle") return all.filter((u) => u.id === "perf/bundle-5mb/bundle.js");
    let metas = all.filter((u) => SITES_RE.test(u.id));
    if (filter) metas = metas.filter((u) => new RegExp(filter).test(u.id));
    if (babelStep > 1) {
        // Stratified by size: sorted by size, every babelStep-th unit (offset in the middle of each stratum).
        const sorted = [...metas].sort((a, b) => a.size - b.size || (a.id < b.id ? -1 : 1));
        metas = sorted.filter((_, i) => i % babelStep === Math.floor(babelStep / 2));
    }
    return metas;
}

function loadSetUnit(m) {
    if (m.newfn !== undefined) {
        const body = `return a * ${m.newfn} + b; // fn ${m.newfn}`;
        return {id: m.id, source: `(function anonymous(a,b\n) {\n${body}\n})`, sourceType: "script"};
    }
    return loadUnit(m);
}

// ---- worker ----

function makeImpl(impl) {
    if (impl === "rs") {
        // BENCH_ADDON: directory of another build (index.js + .node), e.g. a saved baseline.
        const addon = require(process.env.BENCH_ADDON ? path.resolve(process.env.BENCH_ADDON) : "../crates/taintflow-node");
        return (u) => addon.transform(u.source, {sourceType: u.sourceType, filename: u.id, sourceMap: true});
    }
    const {refTransform} = require("./reference/babel-ref.js");
    return (u) => refTransform(u.source, {sourceType: u.sourceType, filename: u.id});
}

function task({impl, metas, runs}) {
    const fn = makeImpl(impl);
    const units = metas.map(loadSetUnit);
    const ms = units.map(() => []);
    const ok = units.map(() => true);
    const hash = units.map(() => null);
    const passMs = [];
    for (let pass = 0; pass <= runs; pass++) {
        let total = 0;
        units.forEach((u, i) => {
            const t = process.hrtime.bigint();
            let out = null;
            try {
                out = fn(u);
            } catch {
                ok[i] = false;
            }
            const d = Number(process.hrtime.bigint() - t) / 1e6;
            total += d;
            if (pass > 0) ms[i].push(d);
            if (pass === 0 && impl === "rs") {
                hash[i] = out ? crypto.createHash("sha256").update(out.code).update("\0")
                    .update(typeof out.map === "string" ? out.map : JSON.stringify(out.map)).digest("hex").slice(0, 16) : "error";
            }
        });
        passMs.push(total);
        process.stderr.write(`  ${impl} ${pass === 0 ? "warm-up" : `run ${pass}`}: ${units.length} units, ${(total / 1e3).toFixed(1)} s\n`);
    }
    return {
        passMs,
        units: units.map((u, i) => ({id: u.id, bytes: Buffer.byteLength(u.source), ms: median(ms[i]), ok: ok[i], hash: hash[i] ?? undefined})),
    };
}

// ---- stats / tables ----

function median(xs) {
    const s = [...xs].sort((a, b) => a - b);
    return s.length ? s[(s.length - 1) >> 1] : NaN;
}

function quantile(sorted, q) {
    return sorted.length ? sorted[Math.min(sorted.length - 1, Math.ceil(q * sorted.length) - 1)] : NaN;
}

function stats(units) {
    const s = units.map((u) => u.ms).sort((a, b) => a - b);
    return {n: s.length, totalMs: s.reduce((a, b) => a + b, 0), p50: quantile(s, 0.5), p95: quantile(s, 0.95), max: s[s.length - 1],
        bytes: units.reduce((a, u) => a + u.bytes, 0), failed: units.filter((u) => !u.ok).length};
}

const fmt = (ms) => ms >= 1000 ? `${(ms / 1000).toFixed(2)} s` : `${ms.toFixed(ms < 10 ? 2 : 1)} ms`;
const ratio = (a, b) => `${(a / b).toFixed(1)}×`;

function row(name, st) {
    return `| ${name} | ${st.n} | ${(st.bytes / 1e6).toFixed(1)} MB | ${fmt(st.totalMs)} | ${fmt(st.p50)} | ${fmt(st.p95)} | ${fmt(st.max)} |`;
}

function speedRow(name, a, b) {
    return `| ${name} | | | ${ratio(a.totalMs, b.totalMs)} | ${ratio(a.p50, b.p50)} | ${ratio(a.p95, b.p95)} | ${ratio(a.max, b.max)} |`;
}

const HEADER = "| | units | size | total | p50 | p95 | max |\n|---|---|---|---|---|---|---|";

/** Markdown tables: per set, each result file's stats; speedups of the last rs vs babel. */
function tables(results) {
    const out = [];
    for (const set of SETS) {
        const have = results.filter((r) => r.sets[set]);
        if (!have.length) continue;
        out.push(`### ${set}\n\n${HEADER}`);
        for (const r of have) {
            for (const impl of ["rs", "babel"]) {
                const units = r.sets[set][impl];
                if (units) out.push(row(`${r.label} ${impl}`, stats(units)));
            }
        }
        // Babel vs the last Rust result, on the units Babel ran.
        const babel = have.map((r) => r.sets[set].babel).filter(Boolean).pop();
        const rsAll = have.map((r) => [r.label, r.sets[set].rs]).filter(([, x]) => x);
        if (babel && rsAll.length) {
            const ids = new Set(babel.map((u) => u.id));
            const b = stats(babel);
            for (const [label, rs] of rsAll) {
                const sub = rs.filter((u) => ids.has(u.id));
                if (sub.length !== babel.length) continue;
                if (sub.length !== rs.length) out.push(row(`${label} rs (Babel's units)`, stats(sub)));
                out.push(speedRow(`speedup ${label} rs vs babel`, b, stats(sub)));
            }
        }
        if (rsAll.length >= 2) {
            const [[la, a], [lb, b]] = [rsAll[0], rsAll[rsAll.length - 1]];
            out.push(speedRow(`speedup ${lb} vs ${la}`, stats(a), stats(b)));
            const hb = new Map(b.map((u) => [u.id, u.hash]));
            const diff = a.filter((u) => u.hash && hb.has(u.id) && hb.get(u.id) !== u.hash);
            out.push(`\nRust output ${la} vs ${lb}: ${diff.length ? `${diff.length} units DIFFER (e.g. ${diff.slice(0, 3).map((u) => u.id).join(", ")})` : "byte-identical (code + map) on every unit"}`);
        }
        out.push("");
    }
    return out.join("\n");
}

async function main() {
    const o = args();
    if (o.compare) {
        const results = o.compare.map((f) => JSON.parse(fs.readFileSync(path.resolve(f), "utf8")));
        console.log(tables(results));
        return;
    }
    const impls = o.impl === "both" ? ["rs", "babel"] : [o.impl];
    const label = o.label || `${o.impl}-${new Date().toISOString().replace(/[:.]/g, "-")}`;
    const result = {label, date: new Date().toISOString(), runs: o.runs, babelStep: o.babelStep, sets: {}};
    for (const set of o.sets) {
        result.sets[set] = {};
        for (const impl of impls) {
            const metas = setMetas(set, {filter: o.filter, babelStep: impl === "babel" && set === "sites" ? o.babelStep : 1});
            process.stderr.write(`${set} / ${impl}: ${metas.length} units\n`);
            const [r] = await runPool(__filename, [{impl, metas, runs: o.runs}], {jobs: 1, timeoutMs: 24 * 3600e3});
            if (r.harnessError) throw new Error(r.harnessError);
            result.sets[set][impl] = r.units;
            result.sets[set][`${impl}PassMs`] = r.passMs;
            writeReport(`bench-${label}`, result); // partial results survive a later crash
        }
    }
    const file = writeReport(`bench-${label}`, result);
    console.log(tables([result]));
    console.log("report:", file);
}

if (isMainThread) main().catch((e) => { console.error(e); process.exitCode = 1; });
else serve(task);
