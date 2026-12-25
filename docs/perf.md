# taintflow-rs: performance

## Tools

- `harness/bench.js` — addon `transform` vs Babel `refTransform` (see its header).
  `node harness/bench.js [--impl rs|babel|both] [--sets sites,bundle,newfn]`,
  `--compare a.json b.json [babel.json]` prints tables and checks that two Rust
  builds produce byte-identical output (sha256 of code + map per unit).
  `BENCH_ADDON=<dir>` benchmarks another build (e.g. a saved baseline).
- `crates/taintflow-prof` — `cargo run --release -p taintflow-prof -- [--runs N]
  [--flamegraph out.svg] FILE`: median per-stage timings (`stage-timings` feature
  of `taintflow`, compiled out otherwise) and a SIGPROF sampling profile (pprof,
  flamegraph via inferno). Linux `perf` was unavailable; profiles come from pprof,
  whose `setitimer` sampler needs no privileges. Build with
  `CARGO_PROFILE_RELEASE_DEBUG=line-tables-only` for symbol names.

## Profile of `perf/bundle-5mb` (baseline)

5.3 MB in, 29 MB code + 5.6 MB map out. Baseline build (default release
profile), median of 3: **4.49 s**.

Stages:

| stage | ms | % |
|---|---|---|
| renamer (hygiene, `renamer_keep_contexts`) | 2162 | 48.1 |
| preset-env chain | 589 | 13.1 |
| codegen (+ mappings) | 512 | 11.4 |
| taint pass | 201 | 4.5 |
| fixer | 183 | 4.1 |
| AST drop | 176 | 3.9 |
| parse | 141 | 3.1 |
| strip PURE spans | 135 | 3.0 |
| assignments | 105 | 2.3 |
| sourcemap build + write | 87 | 1.9 |
| others (resolver, v-shield ×2, explicit resource management, typeof symbol, helpers, keyword idents, top-level names) | 230 | 5.1 |

Top 10 functions by self samples (13 259 samples at 997 Hz):

| % | function |
|---|---|
| 21.0 | `hashbrown` group probe (`_mm_movemask_epi8`) under `Scope::can_rename` |
| 19.7 | `FxHashSet<Id>::contains_key` under `Scope::can_rename` |
| 2.8 | `swc_ecma_codegen` `emit_with` |
| 2.7 | `StripPure` traversal |
| 2.6 | `drop_glue<Expr>` |
| 1.9 | `fixer` `unwrap_expr` |
| 1.8 | `Intercept::visit_mut_expr` |
| 1.8 | `FxHashSet<Id>::contains` (renamer) |
| 1.6 | `Id` equality (renamer) |
| 1.6 | `span()` |

Inclusive: `rename_in_normal_mode` 45.6 %, of which `can_rename` 44.2 %.

`can_rename` (swc_ecma_transforms_base 52.0.4, `rename/analyzer/scope.rs`) checks
a candidate name against every binding the program has already assigned that
name (normal mode keeps one flat `ReverseMap` for the whole program). Minified
code names thousands of parameters `e`, `t`, `n`: each new one scans all the
previous ones — quadratic.

## Optimizations

Each is checked by `cargo test --workspace --all-features`, the addon's
`npm test` and the contract and robustness runs. The complete benchmark shows the Rust output
(code + map) is **byte-identical** to the baseline on all 13 464 units.

| change | bundle-5mb | new-function-10k |
|---|---|---|
| Indexed renamer clash test: vendored `swc_ecma_transforms_base` 52.0.4, `Scope::can_rename_normal`; renamer 2162 → 196 ms | 4.49 → 2.51 s | — |
| Release profile: `lto = "fat"`, `codegen-units = 1` (`panic` stays `unwind`) | 2.51 → 2.39 s | — |
| Allocator fix: the addon's mimalloc v3 crashed a second worker_thread that loaded it; now mimalloc v2 | 2.40 → 2.53 s | 2.79 → 2.47 s |
| Kept big-stack worker: kept 512 MiB-stack worker per calling thread for inputs ≤ 8 KiB (spawning costs 70–100 µs here); reply before the AST is dropped | 2.53 → 2.30 s | 2.47 → 0.55 s |
| Skip the no-op v-flag restore walk, FxHash | 2.30 → 2.24 s | 0.55 → 0.53 s |

The bundle numbers come from `taintflow-prof` (first two rows) and from the
bench (the rest). Both are single runs; measurements are noisy to a few percent.

Tried and dropped:
- Folding `StripPure` into an earlier walk. `fixer` keys parenthesis spans
  by span, so making PURE spans dummy before it could move a `(` mapping.
  Pure spans also show up in nearly every large unit (25–3826 per unit), so
  skipping the walk when there are none would rarely save anything.
- The system allocator in the addon: the bundle takes 3.78 s instead of 2.40 s.

## Results (bench, single-threaded, median of 3 after 1 warm-up)

Babel runs on a size-stratified 1/10 sample of real-site bundles (346 units, 27 MB);
the full Babel pass is about 35 min per run. Speedups are computed on those
same 346 units.

| set | | units | total | p50 | p95 | max |
|---|---|---|---|---|---|---|
| real-site bundles | Rust before | 3463 | 229.7 s | 1.70 ms | 228 ms | 9.63 s |
| real-site bundles | Rust after | 3463 | 175.8 s | 1.52 ms | 181 ms | 7.10 s |
| real-site bundles sample | Babel | 346 | 207.1 s | 24.4 ms | 2.84 s | 24.44 s |
| real-site bundles sample | Rust before | 346 | 19.9 s | 1.93 ms | 216 ms | 3.39 s |
| real-site bundles sample | Rust after | 346 | 15.3 s | 1.68 ms | 171 ms | 2.48 s |
| | **speedup vs Babel (after)** | | **13.6×** | **14.5×** | **16.6×** | **9.9×** |
| bundle-5mb | Babel | 1 | 29.73 s | | | |
| bundle-5mb | Rust before → after | 1 | 4.44 → 2.28 s (13.1× vs Babel) | | | |
| new-function-10k | Babel | 10000 | 45.4 s | 4.31 ms | 6.63 ms | 8.55 ms |
| new-function-10k | Rust before | 10000 | 2.60 s | 0.26 ms | 0.35 ms | 0.64 ms |
| new-function-10k | Rust after | 10000 | 0.56 s | 0.06 ms | 0.06 ms | 0.08 ms |
| | **speedup vs Babel (after)** | | **80×** | **78×** | **104×** | **104×** |

Before vs after (Rust): sites total 1.31×, bundle 1.95×, new-function 4.6×.
The slowest Rust unit takes 7.1 s (a 9.9 MB bundle).

## Profile after (bundle-5mb, 2.24 s)

preset-env 599 ms (27 %), codegen 467 (21 %), renamer 199, taint 193, drop
177 (after the reply), fixer 163, parse 156, strip PURE 133, assignments 87,
sourcemap 78. The profile is now flat. The largest remaining costs are SWC's
own passes (preset-env chain, codegen, fixer), and none of them can be cut
without changing passes.

## Kept worker

The kept worker no longer retires after a caught panic, which removes the race
that could lose the next job. After each job it runs
`hstr::global_atom_store_gc()`: atoms made at run time (renamed bindings, and
so on) otherwise accumulated in the worker thread's store, adding about 18 MiB
per 90 000 names. Cost on new-function-10k: 0.524 → 0.561 s (+7 %, ~4 µs per
call, run after the reply). bundle-5mb is unchanged at 2.23 s. Output is
byte-identical.

## Nesting limit (stack safety)

A stack overflow cannot be caught: before the limit, 800 KB of `a+a+…` (400 000
terms) killed the Node process (SIGSEGV). The vendored parser now counts nesting
(`vendor/README.md`) and refuses input deeper than `MAX_NESTING` with
`Error::Transform("input nesting too deep")`. The limit is set so that the deepest
accepted input of every shape fits the 512 MiB worker stack with a margin.

Calibration: `cargo run --release -p taintflow --features calibrate --example
depth_calibrate -- calibrate [MAX_NESTING] [JOBS] [SHAPE[:MAX_NESTING]…]`. For each of
90 input shapes (each nests one construct `n` times: operators, chains, brackets,
functions, classes, async functions and generators, statements, patterns, …) it finds
the deepest accepted `n`, bisects the smallest stack on which the whole pipeline
handles it (child processes, so an overflow is a signal), and checks that `2n` is
refused, not a crash, on the real stack. Stack per unit of the limit is linear, so
shapes that SWC handles in superlinear time were calibrated with a smaller limit
(the stack is bisected in 1 MiB steps, so small limits overestimate).

Costliest shapes (release build, bytes of stack per level of the limit):

| shape | limit used | deepest accepted n | levels per n | stack | bytes/level |
|---|---|---|---|---|---|
| `a ?? a ?? …` (nullish lowering) | 100 000 | 99 994 | 1 | 655 MiB | 6868 |
| `a?.b ?? a?.b ?? …` | 100 000 | 99 993 | 1 | 655 MiB | 6868 |
| nested `async function` | 10 000 | 9 994 | 1 | 65 MiB | 6816 |
| nested `async function*` | 10 000 | 9 993 | 1 | 65 MiB | 6816 |
| nested async + `for (let … of await …)` + closure | 4 000 | 1 329 | 3 | 18 MiB | 4719 |
| nested `class { async m() {…} }` | 10 000 | 1 998 | 5 | 39 MiB | 4089 |
| `a **= a **= …` | 100 000 | 99 995 | 1 | 345 MiB | 3618 |
| `a += a += …` | 100 000 | 99 995 | 1 | 304 MiB | 3188 |
| nested `function*` | 10 000 | 9 994 | 1 | 26 MiB | 2726 |
| `a+a+…`, `a.b.c…`, `f()()…`, `!!!…`, `new new …` | 100 000 | ~99 994 | 1 | 159 MiB | 1667 |
| `((((…))))`, `[[[[…]]]]`, `{a:{a:…}}` | 100 000 | ~25 000 | 4 | 45–76 MiB | 472–797 |

At 100 000 the nullish shapes needed 655 MiB and crashed at the limit on 512 MiB.
The stack would allow 30 000 (6868 × 30 000 = 197 MiB, 2.6× under 512 MiB), the
limit until v1. It is now **10 000**: 6868 × 10 000 = 66 MiB, 7.8× under 512 MiB,
because some nestings take quadratic time in SWC's passes (below) and the limit
bounds that time too. Every shape reports `refused=Deep` (no crash) at twice its
deepest accepted `n`; none is unbounded except the flat `` `${a}b${a}b…` `` (no
nesting). Debug builds (tests) use a 4 GiB stack: the costliest shape there is
34 KiB per level (async functions), 340 MiB at 10 000. Babel, for comparison, fails
(RangeError) at 383–2546 levels on the same shapes on Node's default stack (`a+`
511, parentheses 831, `if` 2047), so 10 000 is still well beyond Babel.

Not stack, but time: SWC handled some nestings in superlinear time.
`class extends class extends …` was exponential in the resolver (the heritage of a
class expression was visited twice per level: 24 levels 1.5 s); the vendored
resolver visits it once (200 levels: 25 ms). Nested statements were cubic or
quadratic in three passes, all fixed in the vendored crates with byte-identical
output (`vendor/README.md`): block scoping's conflict analysis
(`swc_ecma_compat_es2015`, cubic: it searched every subtree once per enclosing
scope), the resolver's hoisting (each statement list walked all nested blocks
again) and the parser's `else if` chains (each link appended by walking the chain).

CPU seconds of the CLI (release, best of 2, on a shared machine: noisy by tens of
percent), before → after, with the old limit of 30 000 so that every size runs.
`for…of` is `for (const a of b) ` repeated, `{…}` the same with a block body,
`try` is `try{` … `}catch(e){}`, `switch` is `switch(a){case 1:` … `}`, `let` is
`{let a=1;` … `}`:

| shape | 1 000 | 5 000 | 10 000 |
|---|---|---|---|
| `for…of` | 110 → 0.8 | > 300 → 17 | not run → 76 |
| `for…of {…}` | > 300 → 0.9 | > 300 → 21 | not run → 170 |
| `else if` | 0.006 → 0.006 | 0.04 → 0.01 | 0.13 → 0.03 |
| `{{{…}}}` | 0.02 → 0.006 | 0.43 → 0.02 | 1.9 → 0.03 |
| `try` | 0.07 → 0.02 | 1.6 → 0.21 | 6.6 → 0.73 |
| `switch` | 0.02 → 0.01 | 0.50 → 0.06 | 2.2 → 0.21 |
| `let` blocks | 0.05 → 0.03 | 1.2 → 0.53 | 3.7 → 1.6 |
| `for (var a in b)` | 0.02 → 0.02 | 0.51 → 0.45 | 2.1 → 1.8 |
| `if (a)` | 0.007 → 0.006 | 0.02 → 0.02 | 0.03 → 0.03 |

Block scoping's lookup of a usage in all enclosing scopes was quadratic too; it is
now one hash lookup, from counts kept in one walk from the root (not in the table
above: 2 490 nested `for (const a of b)` 6–7 s → 2.7–4 s).

What is left is quadratic in upstream data structures that are not cheap to change:
the renamer gives every scope the ids of its whole subtree (about half of the time
of nested `for…of`), block scoping copies the `var`s of every block into each
enclosing scope, and the resolver walks all enclosing scopes per reference. Lowered
`for…of` produces several temporaries and usages per level, so it stays the slowest
shape: about 340 CPU s at 9 990 levels. So statements have a separate, lower nesting
limit, `MAX_STATEMENT_NESTING` = 2 500 (each statement, block or function body inside
another; Babel's own ceiling is about there, `if` 2047), with the same error. Every
10 000-level case above is now refused; the deepest accepted `for (const a of b)`
nesting (2 499) takes 3–4 s, with a block body (2 levels each, 1 249) about 1.3 s.
Real code does not nest these that deep; a hostile page can make one transform slow
but not crash it. (Since then: next section.)

Overhead (bench, limit build vs the previous one, six alternating pairs): bundle-5mb 2.23–2.45 s vs 2.26–2.34 s, no
difference beyond noise (measurements are noisy to a few percent); new-function-10k 493–579 ms vs 544–637 ms (mean 543 → 585 ms,
about +4 µs per call, which includes the new argument checks in `index.js`; one pair
was faster after). Output is byte-identical on both sets.

## Nested statements with their own bindings

The table and the deepest-accepted figure above used the same binding names at every
level (`for (const a of b)`). With a binding of its own per level
(`for (const x0 of a0) for (const x1 of a1) …`) two more passes were quadratic, both
fixed in the vendored crates with byte-identical output (`vendor/README.md`):

- block scoping's renaming (`rename_decls`) walked the whole subtree of every scope
  that found a possibly conflicting name: 91 % of 35 s at 2 400 levels;
- the renamer gave every scope the ids of its whole subtree (`data.all`), and every
  block the `var`s of its nested blocks (most of the rest; 70 % of nested `for…of`
  with the same names).

Two quadratic parts are left in `swc_ecma_compat_es2015`, not cheap to change while
keeping the output: block scoping copies the `var`s of every block into each
enclosing scope (2 500 nested blocks of 40 `var`s each: 13–30 s; 2 500 nested
`for (using x of a)`: 6 s), and destructuring's fast path walks every statement that
holds a pattern once per enclosing statement list (2 500 nested `for…of` with
`[a] = b` at the bottom: 6 s). Both spend from a work budget (`work_budget` in the
vendored crate: 16 units per `var` copied, one per node walked), and the input is
refused as nested too deep once it is spent. The budget is 210 M units plus 50 per
byte of source (`stack::lowering_work`): 1–2 s of that work, at 4–10 ns per unit;
the corpus needs at most 10 M units and 5 per byte, and the deepest nested
`for (const a of b)` (200 M of the 213 M it gets at 2 499 levels) passes. That leaves
little room: shapes only slightly heavier per level are refused well below the
statement nesting limit (`[…]` from 1 512 levels, `for (var …)` from 2 104, 40 `var`s a
block from 854). (A cache of statement lists found clean, keyed
by address, was tried for destructuring and dropped: a list freed and another one
built at the same address was skipped, leaving a pattern in the output.)

Generator lowering (also used for async functions) is quadratic as well, with a
larger constant: it looks for `yield` in every statement it compiles, down to the
deepest one (an async generator with 1 200 nested `for await (const [a] of b)`: over
10 s, three times that per doubling). It is a 3 700-line port of regenerator; rather
than patch it, statements nested inside generator and async functions have a third
limit, `MAX_GENERATOR_STATEMENT_NESTING` = 800, with ES5 lowering only (counted within
the body of a generator, async function or async arrow; every function body counts
from 0, a plain one not at all). Babel's regenerator overflows Node's stack there
first: at 900–1 200 nested statements in a generator (`{…}` 900–1 000, `if`
1 000–1 200) and below 700 nested `for…of`; outside generators, nested `for…of`
overflows Babel below 600 levels (with destructuring below 300).

The resolver still walks all enclosing scopes per reference; the statement nesting
limit, `MAX_STATEMENT_NESTING` = 2 500, bounds it. Real code does not nest these that
deep; a hostile page can make one transform slow but not crash it.

CPU seconds of the CLI (release; best of 3 after, best of 2 before when under 10 s; on
a shared machine at load average 30–60, noisy by tens of percent, up to 3× under
heavier load), `fix/residuals` → now. `xi`/`ai` are distinct names per level; `[…]`
is `for (const [xi, {yi}] of ai)`; "refused" is `input nesting too deep`, with the time
it takes to refuse:

| shape | 600 | 1 200 | 2 499 |
|---|---|---|---|
| `for (const xi of ai)` | 0.92 → 0.13 | 9.3 → 0.31 | 65 → 1.1 |
| `for (const a of b)` | 0.34 → 0.18 | 1.1 → 0.46 | 11 → 1.2 |
| `for (var xi of ai)` | 1.2 → 0.20 | 8.2 → 0.46 | 69 → refused 1.2 |
| `[…]` | 1.3 → 0.24 | 9.3 → 1.0 | 75 → refused 2.5 |
| `for (const xi of ai)` … `[a] = b` (pattern at the bottom) | 0.87 → 0.39 | 5.1 → 1.2 | 73 → refused 2.0 |
| `for (using xi of ai)` | 1.8 → 0.21 | 13 → 0.65 | 147 → refused 2.4 |
| `{var vi_0=1; … var vi_39=1; …}` (1 MB at 2 490) | 0.88 → 0.51 | 3.8 → refused | 28 → refused 1.3 |
| `for (const xi in ai)` | 0.04 → 0.01 | 0.13 → 0.03 | 0.63 → 0.06 |
| `while`, `if`, `{…}`, `{let …}`, `try`, functions | ≤ 0.03 | ≤ 0.08 | ≤ 0.31 → ≤ 0.04 |

Block bodies, two levels per step: `for (const xi of ai) {…}` 1 249 steps 14 → 0.56;
with a loop closure (`{ g(() => xi); …}`) 14 → 0.62. In generator and async functions
(799 levels, the deepest accepted now): `function*` with `for…of` 2.2 → 0.39, with
`[…]` 2.4 → 0.65; `async function` with `for await` 4.0 → 0.67; `async function*` with
`for await […]` 8.0 → 1.0; 1 200 levels: 6–26 s before, refused now.

The slowest inputs found are now the refused ones near the statement nesting limit
(2.0–2.5 s: they run until the budget is spent); the slowest accepted ones are the
deepest that fit the budget, about 1.2–1.4 s (1 511 levels of `[…]`, 1 235 with the
pattern at the bottom, 853 blocks of 40 `var`s: 0.9 s).

Output (code and map, and the error of every refused unit) is byte-identical to
`fix/residuals` on every unit of the benchmark corpus (none comes near the budget),
and on 45 000 generated programs of nested loops with pattern heads, functions with
pattern parameters, `var`s and `using` (`harness/fuzz-nesting.js`, against the addon
and against the CLI).
