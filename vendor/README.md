# Vendored crates

The vendored swc crates are Apache-2.0 by their authors (the swc project) and are modified as described below; see `LICENSE-APACHE-2.0`.

## swc_ecma_transforms_base 52.0.4

Upstream: crates.io `swc_ecma_transforms_base` **52.0.4**, the exact version that
`swc_core = "=86.0.2"` depends on. It is wired in with `[patch.crates-io]` in the
root `Cargo.toml`. The crate is unchanged apart from
`swc_ecma_transforms_base.patch` (two files under `src/rename/analyzer/`).

What the patch does: in the renamer's normal (non-mangle) mode,
`Scope::can_rename` scans every binding already given the candidate name
anywhere in the program. That is quadratic in minified code, where thousands
of parameters are called `e`/`t`/`n`. On `perf/bundle-5mb` it took 48 % of
the time. `Scope::can_rename_normal` gives the same answer from a per-scope
index of the already-assigned ids in `data.all`. The index is built lazily,
once a name has more than 32 holders. A `debug_assert` checks every answer
against the original scan, and debug test builds run it. `ReverseMap::flat_len`
supports it. Mangle mode is untouched. See `docs/perf.md`.

Verified: Rust output (code + map) is byte-identical with and without the
patch on every unit of the benchmark corpus.

### Re-applying on an swc upgrade

1. Bump `swc_core` / `swc_ecma_preset_env` in the root `Cargo.toml` and run
   `cargo update -p swc_core`. Then look up the `swc_ecma_transforms_base`
   version in `Cargo.lock`. If you temporarily remove `[patch.crates-io]`
   first, the lockfile shows the registry version.
2. If that version already contains an equivalent fix (look for
   `can_rename` in `src/rename/analyzer/scope.rs`), delete this directory and
   the `[patch.crates-io]` entry.
3. Otherwise copy the new version's crate from `~/.cargo/registry/src/*/` to
   `vendor/swc_ecma_transforms_base`, drop `.cargo-ok`,
   `.cargo_vcs_info.json` and `Cargo.lock`, and apply the patch:
   `cd vendor/swc_ecma_transforms_base && patch -p1 < ../swc_ecma_transforms_base.patch`.
   Resolve any rejects, then regenerate the patch with
   `diff -ruN <registry copy>/src src`, so that its paths are `a/src/...` and `b/src/...`.
4. Run `cargo test --workspace --all-features` (this exercises the
   `debug_assert`), then run `node harness/contract.js`, `node harness/robustness.js` and
   `node harness/behaviour.js`. Finally run
   `node harness/bench.js --impl rs` and `--compare` it with the previous run
   to check that the output is byte-identical.

## swc_ecma_parser 48.1.1

Upstream: crates.io `swc_ecma_parser` **48.1.1** (the version `swc_core = "=86.0.2"`
depends on), wired in with `[patch.crates-io]` in the root `Cargo.toml`. The crate
is unchanged apart from `swc_ecma_parser.patch` (`src/error.rs`, `src/lexer/mod.rs`,
`src/parser/{mod,expr,stmt,pat,class_and_fn}.rs`).

What the patch does: a **nesting limit**. Every pass of the pipeline (the parser
itself, the visitors, codegen, even dropping the AST) recurses as deep as the input
nests, and a stack overflow cannot be caught: it kills the process, in Node every
worker thread with it. `Parser::set_max_nesting(n)` makes the parser fail with
`SyntaxError::NestingTooDeep` ("input nesting too deep") instead of building an AST
nested deeper than `n` levels, and `Parser::nesting_too_deep()` reports it even if a
speculative parse swallowed that error. A level is counted:

- per recursive descent: `parse_stmt_like` (every statement, block and function
  body), `parse_assignment_expr`, `parse_unary_expr`, `parse_lhs_expr`,
  `parse_member_expr_or_new_expr_inner` (`new new X`),
  `parse_binding_pat_or_ident` (destructuring patterns);
- per step of the chains the parser builds iteratively, without recursing: binary
  operators (`parse_bin_op_recursively`), member/call/tagged-template chains
  (`parse_postfix_chain`), and `else if` (`parse_if_stmt`).

So the depth of the AST, and with it the recursion depth of every later pass, is at
most a constant times the limit. The default is unlimited (other users of the crate
inside swc are unaffected). taintflow sets it from the stack size
(`crates/taintflow/src/stack.rs`, `MAX_NESTING`), calibrated with
`crates/taintflow/examples/depth_calibrate.rs` (docs/perf.md). Accepted input
parses exactly as before.

The patch also adds **strict-mode early errors** that upstream misses, in strict code
only (modules, `"use strict"` code, classes, and scripts parsed strict for the
`strictContext` option), as Babel and engines report them: `\8` and `\9` escapes
in strings, duplicate parameter names (`SyntaxError::DuplicateParam`; functions,
methods and arrows), `eval`/`arguments` as a shorthand target of an object pattern
(`({eval} = o)`, `({arguments = 1} = o)`), and `delete` of a parenthesized
identifier (`delete (x)`). Sloppy code parses as before. A strict function with
duplicate parameters is refused also when only its body's directive makes it strict
(`function f(a, a) { "use strict" }`).

**Conformance fixes**, where upstream accepts or refuses differently from engines.
Each is covered by cases of `crates/taintflow/tests/fixtures/parser_conformance.json`
(the verdicts of V8 and Babel 7.29, which agree on all of them; the harness test
`reference/conformance.test.js` checks the fixture against both):

- `for (var k = 1 in o)` (Annex B.3.5, sloppy code) in a function body. The
  initializer of a `var` in a `for` head inherited the `[+In]` context of the
  statement, which every function body has, so `1 in o` was read as the initializer
  and the head failed; it is now parsed `[~In]` everywhere, as the grammar says (which
  also refuses `for (var k = 1 in o;;)` there). The initializer is refused for a
  pattern (`for (var [a] = 1 in o)`), as for `let`/`const` and in strict code.
- `\8` and `\9` in a template: refused in an untagged template, sloppy code too; in a
  tagged one the cooked string is undefined (as for `\01` or `\xg`), where upstream
  accepted both and cooked them as `8` and `9`.
- `\08` and `\09` (`\0` before `8` or `9`, a legacy octal escape): refused in strict
  code and in an untagged template, as `\01` is; upstream read them as `\0` and a digit.
- The directive prologue: upstream made a body strict only when its first statement
  starts with a `"use strict"` token, and never an arrow body. Now any `"use strict"`
  directive of the prologue of a script, function or arrow body makes it strict from
  there on, a legacy octal or `\8`/`\9` escape in an earlier directive is then an error
  (`"\01"; "use strict";`), and a string that goes on (`"use strict" + x;`) is no
  directive. Known false positive (upstream had it for a first statement; now also in
  arrow bodies and for a later prologue string): when a string statement starts with a
  `"use strict"` token but is not a directive, the rest of its expression and the token
  after it are lexed as strict code, so a legacy octal literal or escape there is wrongly
  refused: `"use strict" + 010;`, `"use strict".x; 010;`, `"use strict" ? 010 : 0;`.
- Duplicate parameter names (`SyntaxError::DuplicateParam`, "Duplicate parameter name
  `a` not allowed in this context") also in sloppy code where the grammar wants unique
  names: arrow functions, methods (object and class, constructors too) and functions
  with a non-simple parameter list (`function f(a, [a]) {}`, `function f(a, a = 1) {}`).
  A sloppy function with a simple list (`function f(a, a) {}`) stays valid.
- `eval` and `arguments` as a shorthand binding of an object pattern in strict code
  (`var {eval} = o`, `catch ({arguments = 1})`, `function f({eval}) {}`).
- A function or arrow that is strict only through its body's own `"use strict"`:
  its name and parameters were read as sloppy code, so `function eval() { "use strict" }`,
  `function f(eval) { "use strict" }`, `(arguments) => { "use strict" }` and the
  reserved words of strict code there (`function f(package) { "use strict" }`) were
  accepted; they are reported once the body is parsed.

### Re-applying on an swc upgrade

As for `swc_ecma_transforms_base` above: copy the new `swc_ecma_parser` from
`~/.cargo/registry/src/*/` to `vendor/swc_ecma_parser`, drop `.cargo-ok`,
`.cargo_vcs_info.json` and `Cargo.lock`, `cd vendor/swc_ecma_parser && patch -p1 <
../swc_ecma_parser.patch`, resolve rejects (look for new iterative loops that build
nested nodes: they need a `deepen()` per step), regenerate the patch with
`diff -ruN a/src b/src`. Then run `cargo test --workspace --all-features` (the
`deep` tests), re-run the calibration (every shape must report `refused=Deep`, none
`UNBOUNDED` except the flat `template_flat`), and `node harness/contract.js`, `node harness/robustness.js` and
`node harness/behaviour.js`.
