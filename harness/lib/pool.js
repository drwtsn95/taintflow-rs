"use strict";
// worker_threads pool: the run script is both the main program and the worker
// (`serve(handler)` in a worker, `runPool(file, tasks)` in main).
const {Worker, parentPort, isMainThread, workerData} = require("node:worker_threads");
const os = require("node:os");

const HEAP_MB = 16384;
const STACK_MB = 256; // acorn/astring/Babel on very deep ASTs

function serve(handler) {
    parentPort.on("message", async ({id, task}) => {
        let result;
        try {
            result = await handler(task, workerData);
        } catch (e) {
            result = {harnessError: String(e && e.stack || e)};
        }
        parentPort.postMessage({id, result});
    });
}

/**
 * Runs `tasks` through `file` workers. Results come back in task order.
 * A task that exceeds `timeoutMs` or kills its worker yields {harnessError}.
 */
function runPool(file, tasks, {jobs = os.availableParallelism(), timeoutMs = 30 * 60e3, data = {}, onResult} = {}) {
    return new Promise((resolve) => {
        const results = new Array(tasks.length);
        let next = 0, done = 0, live = 0;
        const t0 = Date.now();
        const progress = () => {
            if (done % 200 === 0 || done === tasks.length) {
                process.stderr.write(`  ${done}/${tasks.length} (${((Date.now() - t0) / 1e3).toFixed(0)} s)\n`);
            }
        };
        const finish = (i, r) => {
            results[i] = r;
            done++;
            if (onResult) onResult(r, tasks[i], i);
            progress();
        };
        const spawn = () => {
            const w = new Worker(file, {workerData: data, resourceLimits: {maxOldGenerationSizeMb: HEAP_MB, stackSizeMb: STACK_MB}});
            live++;
            let cur = -1, timer = null;
            const feed = () => {
                if (next >= tasks.length) {
                    cur = -1;
                    w.terminate();
                    return;
                }
                cur = next++;
                timer = setTimeout(() => {
                    const i = cur;
                    cur = -1;
                    finish(i, {harnessError: `timeout after ${timeoutMs / 1e3} s`});
                    w.terminate();
                }, timeoutMs);
                w.postMessage({id: cur, task: tasks[cur]});
            };
            w.on("message", ({id, result}) => {
                clearTimeout(timer);
                if (id === cur) finish(id, result);
                feed();
            });
            w.on("error", (e) => {
                clearTimeout(timer);
                if (cur >= 0) finish(cur, {harnessError: `worker died: ${e && e.stack || e}`});
                cur = -1;
            });
            w.on("exit", () => {
                clearTimeout(timer);
                live--;
                if (cur >= 0) finish(cur, {harnessError: "worker exited"});
                if (next < tasks.length) spawn();
                else if (live === 0) resolve(results);
            });
            feed();
        };
        if (tasks.length === 0) return resolve(results);
        for (let i = 0; i < Math.min(jobs, tasks.length); i++) spawn();
    });
}

/**
 * Common CLI flags: --filter <regex>, --limit <n>, --jobs <n>, --failed <report name>,
 * --options <json> (options object for both Rust and the reference, as the Node addon takes it),
 * --timeout <s> (per unit; default 1800).
 */
function cliArgs(argv = process.argv.slice(2)) {
    const o = {filter: null, limit: Infinity, jobs: os.availableParallelism(), options: {}};
    for (let i = 0; i < argv.length; i++) {
        if (argv[i] === "--filter") o.filter = new RegExp(argv[++i]);
        else if (argv[i] === "--limit") o.limit = Number(argv[++i]);
        else if (argv[i] === "--jobs") o.jobs = Number(argv[++i]);
        else if (argv[i] === "--failed") o.failed = argv[++i]; // re-run non-passing units of out/<name>.json
        else if (argv[i] === "--options") o.options = parseOptions(argv[++i]);
        else if (argv[i] === "--timeout") o.timeoutMs = Number(argv[++i]) * 1e3;
    }
    return o;
}

function parseOptions(json) {
    const v = JSON.parse(json);
    if (v === null || typeof v !== "object" || Array.isArray(v)) throw new Error("--options must be a JSON object");
    return v;
}

/** Applies cliArgs to a list of unit metas. */
function selectUnits(metas, args) {
    if (args.failed) {
        const r = require(require("node:path").join(__dirname, "..", "out", `${args.failed}.json`));
        const ids = new Set(Object.entries(r).filter(([k]) => k !== "summary" && Array.isArray(r[k]))
            .flatMap(([, v]) => v.map((x) => x.id)));
        metas = metas.filter((u) => ids.has(u.id));
    }
    if (args.filter) metas = metas.filter((u) => args.filter.test(u.id));
    return metas.slice(0, args.limit).sort((a, b) => (b.size || 0) - (a.size || 0));
}

module.exports = {serve, runPool, cliArgs, selectUnits, isMainThread};
