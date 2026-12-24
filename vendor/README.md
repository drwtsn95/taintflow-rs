# Vendored crates

The vendored swc crates are Apache-2.0 by their authors (the swc project) and are modified as described below; see `LICENSE-APACHE-2.0`.

## swc_ecma_transforms_base 52.0.4

Upstream: crates.io `swc_ecma_transforms_base` **52.0.4**, the exact version that
`swc_core = "=86.0.2"` depends on. It is wired in with `[patch.crates-io]` in the
root `Cargo.toml`. The crate is unchanged apart from
`swc_ecma_transforms_base.patch` (two files under `src/rename/analyzer/`, and
`src/resolver/mod.rs`).

What the patch does, part 1 (renamer): in the renamer's normal (non-mangle) mode,
`Scope::can_rename` scans every binding already given the candidate name
anywhere in the program. That is quadratic in minified code, where thousands
of parameters are called `e`/`t`/`n`. On `perf/bundle-5mb` it took 48 % of
the time. `Scope::can_rename_normal` gives the same answer from a per-scope
index of the already-assigned ids in `data.all`. The index is built lazily,
once a name has more than 32 holders. A `debug_assert` checks every answer
against the original scan, and debug test builds run it. `ReverseMap::flat_len`
supports it. Mangle mode is untouched. See `docs/perf.md`.

Part 2 (resolver): `Resolver::visit_mut_class_expr` resolves the super class in
the enclosing scope and then calls `visit_mut_class` in the class's own scope,
which visits the super class a second time. The second visit finds only
identifiers that are already resolved and changes nothing, but it recurses
into nested class expressions, which do the same: `class extends class extends
…` took time exponential in the depth (24 levels: 1.5 s). The patch takes the
super class out of the class for the duration of the inner visit and puts it
back. Verified byte-identical on a sample of corpus files with `class … extends`.

Verified: Rust output (code + map) is byte-identical with and without the
patch on every unit of the benchmark corpus.

### Re-applying on an swc upgrade

1. Bump `swc_core` / `swc_ecma_preset_env` in the root `Cargo.toml` and run
   `cargo update -p swc_core`. Then look up the `swc_ecma_transforms_base`
   version in `Cargo.lock`. If you temporarily remove `[patch.crates-io]`
   first, the lockfile shows the registry version.
2. If that version already contains equivalent fixes (look for
   `can_rename` in `src/rename/analyzer/scope.rs` and `visit_mut_class_expr`
   in `src/resolver/mod.rs`), delete this directory and the
   `[patch.crates-io]` entry. If only one is fixed, drop that part of the patch.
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
is unchanged apart from `swc_ecma_parser.patch` (`src/error.rs`, `src/parser/{mod,expr,stmt,pat}.rs`).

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
