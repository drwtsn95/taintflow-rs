"use strict";
// Differential fuzzing of nested statements: random programs of nested loops, blocks,
// functions, classes and `try` with destructuring patterns, parameters with defaults and
// rest, `var`/`let`/`const` and `using` (the shapes whose passes were made faster for deep
// nesting), with `--generators` also generator and async functions with `yield`/`await`,
// labelled loops, `break`/`continue`, `try`/`finally` and `switch` (generator lowering),
// transformed by this addon and by a reference build; every output (code + map, or the
// error) must be identical. Prints how many programs V8 accepts (`valid`).
//
// usage: REF_ADDON=<dir> node fuzz-nesting.js [--count 20000] [--seed 1] [--jobs 16]
//                                             [--depth 7] [--generators] [--save <dir>]
//        CLI=<bin> REF_CLI=<bin> node fuzz-nesting.js …
//   REF_ADDON   directory of the reference addon (index.js + .node), e.g. a build of the
//               previous release; compared with crates/taintflow-node
//   CLI, REF_CLI  compare two builds of the CLI instead (another allocator: a bug that
//               depends on addresses may show in one and not the other)
//   --save      write every program whose outputs differ to <dir>/<seed>-<i>.js
const fs = require("node:fs");
const path = require("node:path");
const os = require("node:os");
const {execFileSync} = require("node:child_process");
const vm = require("node:vm");
const {Worker, isMainThread, parentPort, workerData} = require("node:worker_threads");

function args(argv = process.argv.slice(2)) {
    const o = {count: 20000, seed: 1, jobs: 16, depth: 7, save: null, generators: false};
    for (let i = 0; i < argv.length; i++) {
        const a = argv[i];
        if (a === "--count") o.count = Number(argv[++i]);
        else if (a === "--seed") o.seed = Number(argv[++i]);
        else if (a === "--jobs") o.jobs = Number(argv[++i]);
        else if (a === "--depth") o.depth = Number(argv[++i]);
        else if (a === "--save") o.save = argv[++i];
        else if (a === "--generators") o.generators = true;
        else throw new Error(`unknown argument ${a}`);
    }
    return o;
}

// xorshift32: the programs depend on the seed only.
function rng(seed) {
    let x = (seed * 2654435761) >>> 0 || 1;
    return () => {
        x ^= x << 13; x >>>= 0;
        x ^= x >>> 17;
        x ^= x << 5; x >>>= 0;
        return x / 4294967296;
    };
}

const HEADS = [
    "const [a]", "const {a: [b]}", "let {a, b}", "var [va, ...rest]", "var [va = 1]", "[a]", "let a",
    "const a", "var va", "{a}", "[a.b]",
];
const LEAVES = [
    "f();", "[a] = b;", "[a, b] = [b, a];", "({a} = b);", "let [z] = y;", "let [z = 1] = y;",
    "var {q} = o;", "var {q, ...w} = o;", "x = `${a}`;", "f(...a);", "var g = ([a]) => a;",
    "var g = ([a] = []) => [a] = b;", "var g = ({a}) => ({...a});", "(() => this)();",
    "class A {}", "", "var v1 = 1, v2 = 2;", "let l1 = 1;",
];
const PARAMS = ["", "a", "[a]", "{a}", "a = 1", "...[a]", "a, {b} = {}", "[a] = []"];
// Only with `--generators`, in the body of a generator / an async function.
const YIELDS = [
    "yield a;", "x = yield a;", "[a] = yield b;", "f(yield a, yield* b);", "if (yield c) f();",
    "yield [a, ...b];", "return yield a;",
];
const AWAITS = [
    "await a;", "x = await a;", "[a] = await b;", "f(await a, await b);", "for await (const [a] of o) f(a);",
    "return await a;",
];

// Names a leaf declares: each gets a suffix of its own (`uid`), so no scope declares one
// twice (an early error that the parser does not report but engines do).
const DECLARED = /\b(z|q|w|g|A|l1|v1|v2)\b/g;

function program(rand, maxDepth, generators) {
    const pick = (xs) => xs[Math.floor(rand() * xs.length)];
    let uid = 0;
    // Innermost function ("", "gen", "async" or "agen"), the loops around in it, its
    // labels: `yield`, `break`, `continue` only where they are allowed.
    let fn = "", loops = 0, labels = [];
    function within(kind, f) {
        const saved = [fn, loops, labels];
        fn = kind; loops = 0; labels = [];
        const s = f();
        [fn, loops, labels] = saved;
        return s;
    }
    function loop(f) {
        loops++;
        const s = f();
        loops--;
        return s;
    }
    function leaf() {
        if (generators) {
            const r = rand();
            if (r < 0.3 && (fn === "gen" || fn === "agen")) return pick(YIELDS);
            if (r < 0.5 && (fn === "async" || fn === "agen")) return pick(AWAITS);
            if (r < 0.6 && loops) {
                const l = labels.length && rand() < 0.5 ? " " + pick(labels) : "";
                return `if (c) ${pick(["break", "continue"])}${l};`;
            }
        }
        const n = ++uid;
        return pick(LEAVES).replace(DECLARED, (m) => `${m}_${n}`);
    }
    function stmts(depth, n) {
        let s = "";
        for (let i = 0; i < n; i++) s += stmt(depth) + " ";
        return s;
    }
    // The body of a loop or `if`: a single statement, so a declaration or an empty
    // leaf goes in a block.
    function body(depth) {
        const r = rand();
        if (r < 0.25) {
            const l = leaf();
            return /^(let |const |class |$)/.test(l) ? `{ ${l} }` : l;
        }
        if (r < 0.35) return ";";
        if (r < 0.45) return "{  }";
        return `{ ${stmts(depth + 1, 1 + Math.floor(rand() * 3))}}`;
    }
    function stmt(depth) {
        if (depth >= maxDepth) return leaf();
        switch (Math.floor(rand() * (generators ? 17 : 12))) {
            case 0: case 1: return loop(() => `for (${pick(HEADS)} in o) ${body(depth)}`);
            case 2: case 3: return loop(() => `for (${pick(HEADS)} of o) ${body(depth)}`);
            case 4: return `{ ${stmts(depth + 1, 1 + Math.floor(rand() * 2))}}`;
            case 5: return within("", () => `function f${Math.floor(rand() * 4)}_${++uid}(${pick(PARAMS)}) { ${stmts(depth + 1, Math.floor(rand() * 3))}}`);
            case 6: return `try { ${stmts(depth + 1, Math.floor(rand() * 2))}} catch (${pick(["e", "[e]", "{message}"])}) { ${stmts(depth + 1, Math.floor(rand() * 2))}}`;
            case 7: return within("", () => `class K${++uid} { constructor(${pick(PARAMS)}) { ${stmts(depth + 1, Math.floor(rand() * 2))}} m([x]) { ${stmts(depth + 1, Math.floor(rand() * 2))}} }`);
            case 8: return `if (c) ${body(depth)} else ${body(depth)}`;
            case 9: return loop(() => `while (c) ${body(depth)}`);
            case 10: return `{ using u${depth} = r; ${stmts(depth + 1, 1)}}`;
            case 12: {
                const kind = pick(["gen", "async", "agen"]);
                const head = {gen: "function*", async: "async function", agen: "async function*"}[kind];
                return within(kind, () => `${head} g${Math.floor(rand() * 4)}_${++uid}(${pick(PARAMS)}) { ${stmts(depth + 1, 1 + Math.floor(rand() * 3))}}`);
            }
            case 13: {
                const l = `l${depth}`;
                labels.push(l);
                const s = loop(() => `${l}: for (${pick(HEADS)} of o) { ${stmts(depth + 1, 1 + Math.floor(rand() * 2))}}`);
                labels.pop();
                return s;
            }
            case 14: return `try { ${stmts(depth + 1, 1 + Math.floor(rand() * 2))}} finally { ${stmts(depth + 1, Math.floor(rand() * 2))}}`;
            case 15: return `switch (c) { case 1: ${stmts(depth + 1, 1)}break; default: ${stmts(depth + 1, 1)}}`;
            case 16: return loop(() => `do ${body(depth)} while (c);`);
            default: return leaf();
        }
    }
    // With generators, half of the programs are the body of an async generator.
    if (generators && rand() < 0.5) {
        return within("agen", () => `async function* main() { ${stmts(0, 1 + Math.floor(rand() * 40)).trim()} }`);
    }
    return stmts(0, 1 + Math.floor(rand() * 40)).trim();
}

// Whether V8 accepts the program as a script (early errors included; it is compiled, not
// run). Node may not know `using` yet: checked as `const`, which scopes the same.
function valid(source) {
    try {
        new vm.Script(source.replace(/\busing (u\d+) =/g, "const $1 ="));
        return true;
    } catch {
        return false;
    }
}

function runCli(bin, file) {
    const out = [];
    for (const flags of [[], ["--module"]]) {
        try {
            out.push(execFileSync(bin, [...flags, "--source-map", file + ".map", file], {encoding: "utf8", stdio: ["ignore", "pipe", "pipe"]}));
            out.push(fs.readFileSync(file + ".map", "utf8"));
        } catch (e) {
            out.push(`error: ${e.stderr}`);
        }
    }
    return out.join("\n\0");
}

function transformAll(addon, source) {
    const out = [];
    for (const sourceType of ["script", "module"]) {
        try {
            const r = addon.transform(source, {sourceType, filename: "fuzz.js"});
            out.push(r.code, r.map ?? "");
        } catch (e) {
            out.push(`error: ${e.message}`);
        }
    }
    return out.join("\n\0");
}

if (isMainThread) {
    const o = args();
    if (!process.env.REF_ADDON && !(process.env.CLI && process.env.REF_CLI)) {
        console.error("Set REF_ADDON (directory of the reference addon), or CLI and REF_CLI.");
        process.exit(2);
    }
    if (o.save) fs.mkdirSync(o.save, {recursive: true});
    const per = Math.ceil(o.count / o.jobs);
    let done = 0, differ = 0, valids = 0, finished = 0;
    for (let j = 0; j < o.jobs; j++) {
        const from = j * per, to = Math.min(o.count, from + per);
        if (from >= to) { finished++; continue; }
        const w = new Worker(__filename, {workerData: {...o, from, to}, resourceLimits: {stackSizeMb: 256}});
        w.on("message", (m) => {
            done++;
            if (m.valid) valids++;
            if (m.differ) {
                differ++;
                if (o.save) fs.writeFileSync(path.join(o.save, `${o.seed}-${m.i}.js`), m.source);
            }
        });
        w.on("exit", () => {
            if (++finished === o.jobs) {
                // `valid`: programs V8 compiles as a script; the others still compare
                // the two builds (both must reject them alike, or not).
                console.log(JSON.stringify({programs: done, valid: valids, validRate: +(valids / done).toFixed(4), differ, seed: o.seed, depth: o.depth, generators: o.generators}));
                process.exit(differ ? 1 : 0);
            }
        });
    }
} else {
    const {from, to, seed, depth, generators} = workerData;
    const cli = process.env.CLI && process.env.REF_CLI;
    const ours = cli ? null : require("../crates/taintflow-node");
    const ref = cli ? null : require(path.resolve(process.env.REF_ADDON));
    const tmp = cli ? fs.mkdtempSync(path.join(os.tmpdir(), "fuzz-nesting-")) : null;
    for (let i = from; i < to; i++) {
        const source = program(rng(seed * 1000003 + i), depth, generators);
        let differ;
        if (cli) {
            const file = path.join(tmp, "p.js");
            fs.writeFileSync(file, source);
            differ = runCli(process.env.CLI, file) !== runCli(process.env.REF_CLI, file);
        } else {
            differ = transformAll(ours, source) !== transformAll(ref, source);
        }
        parentPort.postMessage({i, differ, valid: valid(source), source: differ ? source : undefined});
    }
}
