"use strict";
// Behaviour run: behaviour in headless Chrome.
//
// Fixture mode (default; `node behaviour.js [file-regex]`): for every fixture,
// original / Babel / Rust variants run after the taintflow runtime
// and its init script on `about:blank#<payload>`. Console
// output must be equal for all three, `taintflow.reports` (source.name +
// sink.name) equal for Babel and Rust.
//
// Corpus mode (`node behaviour.js --corpus [--sample N] [--filter re]
// [--jobs N] [--settle MS] [--runs N]`): a differential run over real bundles,
// the real-site JS bundles (`$TAINTFLOW_SITES_RE`) of the corpus that Babel instruments (cached results,
// `lib/refcache.js`); `--sample N` takes N of them stratified by size (default:
// all). Each unit is served as the only script of a page, after the runtime,
// with every other request answered 404. Babel's and Rust's outputs each run
// `--runs` times (default 2); after the `load` event and `--settle` ms
// (default 1500) the page's uncaught errors (by class: constructor name and
// message shape) and its taint reports are recorded. A signal seen in every
// run of one variant and in no run of the other is a stable difference; the
// unit fails if it has one, unless Babel's output broke (an uncaught error
// that only Babel's runs and not the original have: then it is Babel's
// divergence; Rust is then compared with the original's runs, errors only).
// Everything else (timers, chunk loading, randomness) is noise and only
// counted. The original runs as often as each variant.
const fs = require("node:fs");
const path = require("node:path");
const {refTransform} = require("./reference/babel-ref.js");
const {rs} = require("./lib/rs.js");
const {writeReport} = require("./lib/report.js");

// $TAINTFLOW_RUNTIME: a taintflow runtime bundle (JS). $TAINTFLOW_RUNTIME_INIT: optional init script that
// sets up sources/sinks and collects `taintflow.reports`. $PUPPETEER_DIR: directory with node_modules/puppeteer.
if (!process.env.TAINTFLOW_RUNTIME) {
    console.error("TAINTFLOW_RUNTIME is not set: point it at a taintflow runtime bundle (JS file).");
    process.exit(2);
}
const puppeteer = process.env.PUPPETEER_DIR
    ? require(path.join(process.env.PUPPETEER_DIR, "node_modules", "puppeteer"))
    : require("puppeteer");
const RUNTIME = fs.readFileSync(process.env.TAINTFLOW_RUNTIME, "utf8");
const INIT = process.env.TAINTFLOW_RUNTIME_INIT ? fs.readFileSync(process.env.TAINTFLOW_RUNTIME_INIT, "utf8") : "";
const PAYLOAD = "console.log(1+1)";
const FIXTURES = path.join(__dirname, "fixtures", "behaviour");
const END_TIMEOUT_MS = 5000;

/** Chrome from ~/.cache/puppeteer (the installed puppeteer may pin an older version). */
function chromePath() {
    if (process.env.CHROME) return process.env.CHROME;
    const root = path.join(require("node:os").homedir(), ".cache/puppeteer/chrome");
    const v = fs.readdirSync(root).sort().at(-1);
    return path.join(root, v, "chrome-linux64", "chrome");
}

async function runVariant(browser, code) {
    const page = await browser.newPage();
    const log = [];
    let ended;
    const end = new Promise((r) => (ended = r));
    page.on("console", (m) => {
        log.push(`${m.type()}: ${m.text()}`);
        if (m.text() === "END") ended();
    });
    page.on("pageerror", (e) => log.push(`pageerror: ${String(e.message).split("\n")[0]}`));
    await page.goto(`about:blank#${PAYLOAD}`);
    for (const content of [RUNTIME, INIT]) await page.addScriptTag({content});
    const runtimeLog = log.length;
    await page.addScriptTag({content: code}).catch((e) => log.push(`addScriptTag: ${e.message}`));
    await Promise.race([end, new Promise((r) => setTimeout(r, END_TIMEOUT_MS))]);
    const reports = await page.evaluate(() => (taintflow.reports || []).map((r) => `${r.source.name} -> ${r.sink.name}`)).catch((e) => [`evaluate: ${e.message}`]);
    await page.close();
    return {console: log.slice(runtimeLog), runtimeConsole: log.slice(0, runtimeLog), reports: reports.sort()};
}

async function main() {
    const only = process.argv[2] ? new RegExp(process.argv[2]) : null;
    const files = fs.readdirSync(FIXTURES).filter((f) => f.endsWith(".js") && (!only || only.test(f))).sort();
    const browser = await puppeteer.launch({headless: true, executablePath: chromePath(), args: ["--no-sandbox"]});
    const results = [];
    const t0 = Date.now();
    try {
        for (const f of files) {
            const id = `fixtures/behaviour/${f}`;
            const src = fs.readFileSync(path.join(FIXTURES, f), "utf8");
            const res = {id};
            let ref, r;
            try {
                ref = refTransform(src, {sourceType: "script", filename: id}).code;
            } catch (e) {
                res.refError = e.message;
            }
            const out = rs(src, {sourceType: "script", filename: id, sourceMap: false});
            if (out.ok) r = out.code;
            else res.rsError = out.error;
            res.original = await runVariant(browser, src);
            if (ref) res.babel = await runVariant(browser, ref);
            if (r) res.rust = await runVariant(browser, r);
            const eq = (a, b) => JSON.stringify(a) === JSON.stringify(b);
            const problems = [];
            if (!res.original.console.includes("log: END")) problems.push("original did not reach END");
            if (!res.babel) problems.push("Babel failed");
            if (!res.rust) problems.push("Rust failed");
            if (res.babel && !eq(res.original.console, res.babel.console)) problems.push("console: original != Babel");
            if (res.rust && !eq(res.original.console, res.rust.console)) problems.push("console: original != Rust");
            if (res.babel && res.rust && !eq(res.babel.reports, res.rust.reports)) problems.push("reports: Babel != Rust");
            if (res.rust && res.rust.reports.length === 0) problems.push("Rust: no reports");
            res.problems = problems;
            // Babel diverging from the original is a Babel problem, not a Rust failure;
            // Babel and Rust diverging alike is a shared lowering quirk (listed in the report).
            const alike = res.babel && res.rust && eq(res.babel.console, res.rust.console);
            const rustOnly = problems.filter((p) => /Rust|reports/.test(p) && !(alike && p === "console: original != Rust"));
            res.status = rustOnly.length ? "fail"
                : problems.includes("console: original != Rust") ? "pass (Babel and Rust diverge alike)"
                : problems.length ? "pass (Babel diverges)" : "pass";
            results.push(res);
            console.log(`${res.status.padEnd(22)} ${id} ${problems.join("; ")}`);
        }
    } finally {
        await browser.close();
    }
    const summary = {
        fixtures: results.length,
        pass: results.filter((r) => r.status.startsWith("pass")).length,
        fail: results.filter((r) => r.status === "fail").length,
        babelDiverges: results.filter((r) => r.status === "pass (Babel diverges)").length,
        bothDivergeAlike: results.filter((r) => r.status === "pass (Babel and Rust diverge alike)").length,
        wallS: (Date.now() - t0) / 1e3,
    };
    console.log(JSON.stringify(summary, null, 2));
    console.log("report:", writeReport("behaviour", {summary, results}));
    process.exitCode = summary.fail ? 1 : 0;
}

// ---- corpus mode ----

const ORIGIN = "http://taintflow-bench.test";

/**
 * Uncaught error → class: constructor name + message shape. Parts that depend on
 * the code text are elided: quoted strings, numbers, and the callee text V8 puts in
 * "X is not a function" (it differs between the instrumented variants; through the
 * runtime the same error reads "Function.prototype.apply was called on X, which is
 * … and not a function"). Names in "X is not defined" are kept.
 */
function errorClass(error) {
    const message = String(error && error.message !== undefined ? error.message : error);
    const name = error && error.name && error.name !== "Error" && !message.startsWith(error.name) ? `${error.name}: ` : "";
    const line = name + message.split("\n")[0];
    return line
        .replace(/Function\.prototype\.apply was called on .*, which is .* and not a function$/, "X is not a function")
        .replace(/(['"`])(?:\\.|(?!\1).)*\1/g, "'…'")
        .replace(/^(\w*Error: )?.*? is not (a function|a constructor|iterable|an object|a valid)/, "$1X is not $2")
        .replace(/\d+/g, "N")
        .slice(0, 200);
}

function withTimeout(promise, ms, value) {
    let t;
    return Promise.race([promise, new Promise((r) => (t = setTimeout(() => r(value), ms)))]).finally(() => clearTimeout(t));
}

async function runPage(browser, unit, code, settleMs) {
    try {
        return await runPageUnsafe(browser, unit, code, settleMs);
    } catch (e) {
        // The page crashed or the protocol failed: a signal like a load error.
        return {errors: [], reports: [], reportCount: 0, loadError: `harness: ${String(e.message).split("\n")[0].slice(0, 120)}`};
    }
}

async function runPageUnsafe(browser, unit, code, settleMs) {
    const page = await withTimeout(browser.newPage(), 60e3, null);
    if (!page) throw new Error("newPage timed out");
    const errors = [];
    page.on("pageerror", (e) => errors.push(errorClass(e)));
    await withTimeout(page.setRequestInterception(true), 30e3, null);
    const scripts = {
        "/__tf/runtime.js": RUNTIME, "/__tf/init.js": INIT, "/__tf/unit.js": code,
    };
    const type = unit.sourceType === "module" ? " type=\"module\"" : "";
    const html = "<!doctype html><html><head><meta charset=\"utf-8\">" +
        "<script src=\"/__tf/runtime.js\"></script><script src=\"/__tf/init.js\"></script>" +
        `<script src="/__tf/unit.js"${type}></script></head><body></body></html>`;
    page.on("request", (req) => {
        const u = new URL(req.url());
        if (u.origin === ORIGIN && u.pathname === "/index.html") {
            req.respond({status: 200, contentType: "text/html; charset=utf-8", body: html}).catch(() => {});
        } else if (u.origin === ORIGIN && scripts[u.pathname] !== undefined) {
            req.respond({status: 200, contentType: "text/javascript; charset=utf-8", body: scripts[u.pathname]}).catch(() => {});
        } else {
            req.respond({status: 404, contentType: "text/plain", body: ""}).catch(() => {});
        }
    });
    let loadError = null;
    try {
        await page.goto(`${ORIGIN}/index.html#${PAYLOAD}`, {waitUntil: "load", timeout: 60e3});
        await new Promise((r) => setTimeout(r, settleMs));
    } catch (e) {
        loadError = String(e.message).split("\n")[0];
    }
    // A page stuck in a long synchronous task would hold the worker until the
    // protocol timeout: bounded waits.
    const reports = await withTimeout(
        page.evaluate(() => (self.taintflow && taintflow.reports || []).map((r) => `${r.source && r.source.name} -> ${r.sink && r.sink.name}`)),
        30e3, ["evaluate timed out"],
    ).catch((e) => [`evaluate failed: ${String(e.message).split("\n")[0]}`]);
    await withTimeout(page.close().catch(() => {}), 10e3, null);
    return {errors: [...new Set(errors)].sort(), reports: [...new Set(reports)].sort(), reportCount: reports.length, loadError};
}

/** Signals of one run: error classes and taint reports. */
function signals(run) {
    return [...run.errors.map((e) => `error ${e}`), ...run.reports.map((r) => `report ${r}`), ...(run.loadError ? [`load ${run.loadError}`] : [])];
}

/** Items present in every run of `as` and in no run of `bs`. */
function stableOnly(as, bs) {
    const sets = (runs) => runs.map((r) => new Set(signals(r)));
    const A = sets(as), B = sets(bs);
    return [...A[0]].filter((x) => A.every((s) => s.has(x)) && B.every((s) => !s.has(x)));
}

function stratifiedSample(units, n) {
    if (!n || n >= units.length) return units;
    const sorted = [...units].sort((a, b) => a.size - b.size);
    // Evenly spaced over the size order: every size quantile is represented.
    const out = [];
    for (let i = 0; i < n; i++) out.push(sorted[Math.floor((i + 0.5) * sorted.length / n)]);
    return out;
}

async function corpusMain(argv) {
    const {listUnits, loadUnit, SITES_RE} = require("./lib/units.js");
    const {cachedRef} = require("./lib/refcache.js");
    const opt = {sample: 0, filter: null, jobs: 16, settle: 1500, runs: 2};
    for (let i = 0; i < argv.length; i++) {
        const a = argv[i];
        if (a === "--sample") opt.sample = Number(argv[++i]);
        else if (a === "--filter") opt.filter = new RegExp(argv[++i]);
        else if (a === "--jobs") opt.jobs = Number(argv[++i]);
        else if (a === "--settle") opt.settle = Number(argv[++i]);
        else if (a === "--runs") opt.runs = Number(argv[++i]);
    }
    const t0 = Date.now();
    let metas = listUnits().units.filter((u) => u.index === undefined && SITES_RE.test(u.id) && u.id.endsWith(".js"));
    if (opt.filter) metas = metas.filter((u) => opt.filter.test(u.id));
    const candidates = metas.length;
    metas = stratifiedSample(metas, opt.sample);
    // One browser per worker: a browser wedged by a huge page (newPage stops
    // answering) only costs that worker a relaunch and a retry of the unit.
    const launch = () => puppeteer.launch({headless: true, executablePath: chromePath(), args: ["--no-sandbox", "--disable-dev-shm-usage"], protocolTimeout: 120e3});
    const kill = async (b) => {
        await withTimeout(b.close().catch(() => {}), 10e3, null);
        if (b.process()) b.process().kill("SIGKILL");
    };
    const results = [];
    let next = 0, done = 0;
    const work = async () => {
        let browser = await launch();
        try {
            while (next < metas.length) {
                const meta = metas[next++];
                let error;
                for (let attempt = 0; attempt < 2; attempt++) {
                    try {
                        if (!browser.connected) browser = await launch();
                        await runUnit(meta, () => browser);
                        error = null;
                        break;
                    } catch (e) {
                        error = e;
                        await kill(browser);
                        browser = await launch();
                    }
                }
                if (error) {
                    results.push({id: meta.id, status: "harness error", error: String(error && error.stack || error).slice(0, 500)});
                    done++;
                    process.stderr.write(`  ${done}/${metas.length} harness error ${meta.id} ${String(error && error.message || error).slice(0, 200)}\n`);
                }
            }
        } finally {
            await kill(browser);
        }
    };
    const runUnit = async (meta, live) => {
        {
            const unit = loadUnit(meta);
            const res = {id: unit.id, sourceType: unit.sourceType, size: unit.source.length};
            const ref = cachedRef("full", unit.source, {sourceType: unit.sourceType, filename: unit.id});
            if (!ref.ok) {
                res.status = "skipped (Babel fails)";
            } else {
                const out = rs(unit.source, {sourceType: unit.sourceType, filename: unit.id, sourceMap: false});
                if (!out.ok) {
                    res.status = "fail";
                    res.rsError = `${out.errorCode}: ${out.error}`;
                } else {
                    res.original = [], res.babel = [], res.rust = [];
                    for (let k = 0; k < opt.runs; k++) {
                        res.original.push(await runPage(live(), unit, unit.source, opt.settle));
                        res.babel.push(await runPage(live(), unit, ref.code, opt.settle));
                        res.rust.push(await runPage(live(), unit, out.code, opt.settle));
                    }
                    const harnessFailed = [...res.original, ...res.babel, ...res.rust].find((r) => r.loadError && r.loadError.startsWith("harness:"));
                    if (harnessFailed) throw new Error(harnessFailed.loadError);
                    res.babelOnly = stableOnly(res.babel, res.rust);
                    res.rustOnly = stableOnly(res.rust, res.babel);
                    const eq = (a, b) => JSON.stringify(signals(a)) === JSON.stringify(signals(b));
                    res.noisy = !res.babel.every((r) => eq(r, res.babel[0])) || !res.rust.every((r) => eq(r, res.rust[0]));
                    res.equal = !res.noisy && eq(res.babel[0], res.rust[0]);
                    res.reports = res.babel[0].reports.length;
                    // A stable difference is Rust's fault unless Babel's output broke:
                    // an uncaught error that only Babel's runs have and no run of the
                    // original (e.g. Babel output that does not parse). Then Rust is
                    // compared with the original instead: it fails on an error in all
                    // its runs and in no run of the original. An error only Rust's runs
                    // have, and no run of the original, always fails.
                    const origErrors = new Set(res.original.flatMap((r) => signals(r)).filter((x) => x.startsWith("error ")));
                    const broke = (only) => only.some((x) => x.startsWith("error ") && !origErrors.has(x));
                    if (!res.babelOnly.length && !res.rustOnly.length) {
                        res.status = res.equal ? "pass" : "pass (noise only)";
                    } else if (broke(res.rustOnly)) {
                        res.status = "fail";
                    } else if (broke(res.babelOnly)) {
                        res.rustVsOriginal = stableOnly(res.rust, res.original).filter((x) => x.startsWith("error "));
                        res.status = res.rustVsOriginal.length ? "fail" : "pass (Babel diverges)";
                    } else {
                        res.status = "fail";
                    }
                }
            }
            results.push(res);
            done++;
            {
                process.stderr.write(`  ${done}/${metas.length} ${res.status} ${res.id}${res.babelOnly && (res.babelOnly.length || res.rustOnly.length) || res.rsError ? " " + JSON.stringify({babelOnly: res.babelOnly, rustOnly: res.rustOnly, rustVsOriginal: res.rustVsOriginal, rsError: res.rsError}) : ""}\n`);
            }
        }
    };
    await Promise.all(Array.from({length: opt.jobs}, work));
    results.sort((a, b) => a.id.localeCompare(b.id));
    const by = (f) => results.filter(f).length;
    const ran = results.filter((r) => r.babel);
    const summary = {
        candidates, units: results.length,
        ran: ran.length,
        skippedBabelFails: by((r) => r.status === "skipped (Babel fails)"),
        pass: by((r) => r.status.startsWith("pass")),
        identical: by((r) => r.status === "pass"),
        noiseOnly: by((r) => r.status === "pass (noise only)"),
        babelDiverges: by((r) => r.status === "pass (Babel diverges)"),
        fail: by((r) => r.status === "fail"),
        harnessErrors: by((r) => r.status === "harness error"),
        withReports: ran.filter((r) => r.reports > 0).length,
        withErrors: ran.filter((r) => r.original[0].errors.length > 0).length,
        bytes: ran.reduce((s, r) => s + r.size, 0),
        runsPerVariant: opt.runs, settleMs: opt.settle,
        wallS: (Date.now() - t0) / 1e3,
    };
    console.log(JSON.stringify(summary, null, 2));
    console.log("report:", writeReport("behaviour-corpus", {summary, failures: results.filter((r) => r.status === "fail" || r.status === "harness error"), results}));
    process.exitCode = summary.fail || summary.harnessErrors ? 1 : 0;
}

if (process.argv[2] === "--corpus") corpusMain(process.argv.slice(3));
else main();
