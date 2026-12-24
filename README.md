# taintflow-rs

A Rust/SWC port of the taintflow (<https://github.com/Invizory/taintflow>; fork <https://github.com/drwtsn95/taintflow>) Babel instrumentation
(preset-env ES5 lowering, then the compound-assignment rewrite, then taintflow interception),
with the same output contract as the Babel pipeline it replaces. It takes a classic script
or an ES module, lowers it to ES5, adds taintflow interception and the assignments
transform, and returns code plus a source map.

v1 scope: `script` and `module` sources, full ES5 lowering (block scoping included),
the `/* taintflow:transformed */` marker, a source map, and the optional
`wrapTryCatch` wrapper. Other source kinds are not supported.

## Layout

| path | what |
|---|---|
| `crates/taintflow-transform` | the taint pass (interception, assignments) |
| `crates/taintflow` | library: parse, lowering, taint pass, codegen, source map |
| `crates/taintflow-node` | Node addon `@taintflow/transform-rs` (napi-rs) |
| `crates/taintflow-cli` | CLI `taintflow-rs` |
| `crates/taintflow-prof` | profiling tool (per-stage timings, flamegraph) |
| `harness/` | equivalence and speed harness against the Babel reference |
| `vendor/` | patched `swc_ecma_transforms_base`, `swc_ecma_parser`, `swc_ecma_compat_es2015` and `swc_ecma_compat_es2022` ([vendor/README.md](vendor/README.md)) |

## API

Rust (`taintflow` crate):

```rust
use taintflow::{transform, Options, SourceType};
// SourceType::Script or Module; the filename is sources[0] of the map.
// Defaults: ES5 lowering, source map on, no try/catch wrapper.
let mut opts = Options::new(SourceType::Script, "https://example.com/a.js");
opts.wrap_try_catch = false;
let out = transform(&source, &opts)?;  // out.code, out.map (Option<String>)
```

`Options` and `Error` are `#[non_exhaustive]`: build options with `Options::new` (or
`Default`) and set fields, and match errors with a wildcard arm.

Node (`@taintflow/transform-rs`, types in `crates/taintflow-node/index.d.ts`):

```js
const { transform } = require('@taintflow/transform-rs');
const { code, map } = transform(source, {
  sourceType: 'script',      // 'script' | 'module'
  filename: url,             // sources[0] of the map
  sourceMap: true,           // default true
  wrapTryCatch: false,       // default false
});
// map is a JSON string (or null if sourceMap is false); use JSON.parse(map)
```

`transform` is synchronous. Errors are thrown with `e.code` of `'Parse'` (plus 1-based
`e.line` and 0-based `e.column`), `'Transform'` or `'Internal'`. `'Transform'` covers
invalid arguments (a source that is not a string, a missing or ill-typed option) and
input nested too deeply (below). A panic inside the transform becomes an `Internal`
error, prints nothing, and does not kill the process. The `_lowering` option is
internal (contract tests only). The addon is safe to load in several `worker_threads`.

Deeply nested input: every pass recurses as deep as the input nests, and a stack
overflow cannot be caught (in Node it kills the process). The parser therefore stops
at `MAX_NESTING` = 10 000 levels (a level per statement, assignment or unary
expression, operand of a binary operator, step of a member/call chain, `else if`,
destructuring pattern; parentheses and brackets cost about 4) and the transform fails
with a `Transform` error, message `input nesting too deep`. The costliest shape needs
about 13 % of the 512 MiB worker stack at the limit; if only a smaller stack can be
allocated, the limit shrinks with it. Statements alone (each statement, block or
function body inside another) have a lower limit, `MAX_STATEMENT_NESTING` = 2 500
levels, with the same error: some SWC passes take time quadratic in that depth
(docs/perf.md). With ES5 lowering, statements nested inside a generator or async
function have a lower one still, `MAX_GENERATOR_STATEMENT_NESTING` = 800 levels
(their lowering is the slowest such pass), and what is left quadratic in block
scoping and destructuring has a work budget; input that exceeds it fails the same
way. Babel fails on such input too, earlier: with a `RangeError` at a few
hundred to a few thousand levels (300–2 500).

Strings cross the napi boundary as UTF-8: a lone surrogate code unit in the source
string (0xD800–0xDFFF without its pair, as JS strings allow) becomes U+FFFD in the
output, where Babel keeps it. Escape sequences such as `"\uD800"` in the source text
are plain ASCII and are kept.

CLI:

```
taintflow-rs [--module] [--filename URL] [--source-map FILE] [--wrap-try-catch] [INPUT|-]
```

Output code goes to stdout; the map is written to `--source-map FILE`. Input that is not
valid UTF-8 is decoded with U+FFFD for every invalid sequence (as a browser decodes a
UTF-8 script). Errors go to stderr with exit code 1.

## Build

```sh
cargo build --release                      # library and CLI (target/release/taintflow-rs)
cd crates/taintflow-node
npm install && npm run build               # napi build --platform --release; linux-x64 only in v1
```

Toolchain: `rust-toolchain.toml`. `swc_core` and `swc_ecma_preset_env` are pinned with `=`;
change them only together with a re-run of the benchmarks.

## Tests

```sh
cargo test --workspace --all-features
(cd crates/taintflow-node && npm test)     # node --test __test__/node.test.js
cd harness && npm install
```

Corpus runs (the corpus, a directory of JS files and HTML pages incl. bundles from real sites, is
`$TAINTFLOW_CORPUS`; real-site bundle ids match `$TAINTFLOW_SITES_RE`, default `^sites-`.
`behaviour.js` also needs `$TAINTFLOW_RUNTIME` (a taintflow runtime bundle), optionally
`$TAINTFLOW_RUNTIME_INIT` (init script that sets up sources/sinks and `taintflow.reports`) and
`$PUPPETEER_DIR` (directory with `node_modules/puppeteer`, else `require('puppeteer')`);
`$CHROME` (path to a Chrome binary for `behaviour.js`; default: the newest build under
`~/.cache/puppeteer/chrome`); `$BENCH_ADDON` (for `bench.js`: directory holding another addon build, i.e.
`index.js` + the `.node` file, e.g. a saved baseline, see docs/perf.md; default `crates/taintflow-node`). Babel results are cached in `harness/.cache`). Each script takes `[--filter re] [--limit n] [--jobs n] [--failed <report>]`
and writes `harness/out/<name>.json`:

| script | checks |
|---|---|
| `node contract.js` | on ES5 units the taint pass (`_lowering: 'none'`) equals the Babel reference plugin after normalisation |
| `node robustness.js` | where Babel instruments a unit, Rust must too: no throw, output parses, no post-ES5 syntax |
| `node behaviour.js` | in headless Chrome, console output equal for original / Babel / Rust; taint reports equal for Babel and Rust |
| `node behaviour.js --corpus [--sample n] [--jobs n] [--settle ms] [--runs n]` | differential run over the real-site bundles Babel instruments: uncaught errors (by class) and taint reports of Babel's and Rust's output, each run twice; only differences stable across both runs count |
| `node sourcemap.js` | mapped original lines of intercept calls agree with Babel's maps |
| `npm run corpus` | all of the above |
| `node bench.js [--impl rs\|babel\|both] [--sets sites,bundle,newfn]` | speed; `--compare a.json b.json [babel.json]` checks byte-identical output |
| `REF_ADDON=dir node fuzz-nesting.js [--count n] [--seed n]` (or `CLI=bin REF_CLI=bin`) | differential: random nested programs with patterns, `var`s and `using`, byte-identical output to a reference build (no corpus needed) |

Profiling: `cargo run --release -p taintflow-prof -- [--runs N] [--flamegraph out.svg] FILE`.
Details and numbers: [docs/perf.md](docs/perf.md).

## Results (v1)

- Robustness, 7049 corpus units: 0 failures on the 6982 units where Babel succeeds;
  Rust also handles 63 units where Babel fails.
- Contract: equal to Babel on all 4606 ES5 units (plus 17 fixtures).
- Behaviour: 14 fixtures x 3 variants, 0 failures. Corpus mode, all 1743 real-site
  JS bundles (261 MB): 1741 ran (original, Babel and Rust output twice each in headless
  Chrome), 0 failures: 1685 identical signals, 2 with run-to-run noise only, 54 where
  Babel's output breaks in the browser (a SyntaxError the original does not have) and
  Rust matches the original. Not run: 1 unit Babel cannot instrument, and 1 bundle
  whose 92 MB instrumented output is too large to serve through the DevTools
  protocol (both variants). Source maps: 99.82 % of 84 047 probes agree; the rest
  are position differences in 60 units.
- Deeply nested input: refused with `input nesting too deep` beyond 10 000 levels
  (2 500 levels of statements), never a crash; no corpus unit comes near the limits.
- Speed (single thread, median of 3): about 13-14x faster than Babel on real bundles
  (sites sample, 13.6x total); `bundle-5mb` 29.7 s to 2.2 s; `new Function`-sized
  inputs 81x faster (10 000 functions, 45.4 s to 0.56 s).

## Accepted differences from the Babel reference

- `import()` is not intercepted (Babel emits invalid code for it).
- Top-level await: nodes whose operands contain `await` are not intercepted
  (the receiver of a method call is preserved).
- Only the marker comment survives; other comments are dropped.
- Names of temporaries and the placement of their `var`s differ.
- Regex `v` flag is kept verbatim; regexes with `s`, `u` or `y` become `new RegExp(...)`.
- User top-level names are never renamed; generated helpers get fresh names instead.
- A marker after a directive prologue counts as "already transformed".
- `(o?.m)(f())` is lowered to `(… : o.m.bind(o))(f())`, as Babel does: if `o.m` is
  not a function, the `TypeError` (reading `bind`) comes before `f()` is evaluated.

## Vendored swc patches

`swc_ecma_transforms_base` 52.0.4 is vendored with a patch that replaces a quadratic
name-clash scan in the renamer with a per-scope index, stops the resolver from
visiting a class expression's super class twice (exponential in nested `class extends`)
and from re-walking nested blocks while hoisting (quadratic).
`swc_ecma_parser` 48.1.1 is vendored with the nesting limit described above and a linear
`else if` chain; accepted input parses exactly as before. `swc_ecma_compat_es2015` 58.0.1
is vendored with a block-scoping conflict analysis that is no longer cubic in the nesting
depth. Output is byte-identical. `swc_ecma_compat_es2022` 56.0.3 is vendored so that
`(a?.b)()` keeps `this` = `a` when the optional chain is lowered, as in Babel. See [vendor/README.md](vendor/README.md).

## License

MIT, see [LICENSE](LICENSE). The vendored swc crates in `vendor/` are Apache-2.0
(see `vendor/LICENSE-APACHE-2.0`). The reference taintflow plugin in `harness/reference/`
is MIT (see `harness/reference/LICENSE-taintflow`).
