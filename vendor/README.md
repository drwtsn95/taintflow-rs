# Vendored crates

The vendored swc crates are Apache-2.0 by their authors (the swc project) and are modified as described below; see `LICENSE-APACHE-2.0`.

## swc_ecma_transforms_base 52.0.4

Upstream: crates.io `swc_ecma_transforms_base` **52.0.4**, the exact version that
`swc_core = "=86.0.2"` depends on. It is wired in with `[patch.crates-io]` in the
root `Cargo.toml`. The crate is unchanged apart from
`swc_ecma_transforms_base.patch` (`src/rename/mod.rs`, two files under
`src/rename/analyzer/`, and `src/resolver/mod.rs`).

What the patch does, part 1 (renamer): two quadratic costs, same result.

- In the renamer's normal (non-mangle) mode, `Scope::can_rename` scans every
  binding already given the candidate name anywhere in the program. That is
  quadratic in minified code, where thousands of parameters are called
  `e`/`t`/`n`. On `perf/bundle-5mb` it took 48 % of the time.
  `Scope::can_rename_normal` gives the same answer from an index of the
  positions (below) where the ids already given each name are used: a range
  query. A `debug_assert` checks every answer against the original scan, and
  debug test builds run it. Mangle mode keeps the scan.
- Upstream's `Scope::prepare_renaming` copied the ids used by every child
  scope into its parent (`data.all`, "used by this scope or children"), and
  the analyzer added a fake usage of each `var` declared in a block to every
  enclosing block up to the function (and appended the list of those `var`s
  once per enclosing block). Every scope held its whole subtree: quadratic in
  the nesting depth (2 400 nested `for (const a of b)`: 70 % of 3.5 s). Now
  `data.all` holds only the scope's own ids, the scopes are numbered in
  pre-order (`Scope::pre`/`end`), and `Uses` maps each id to the positions of
  the scopes that use it, so "this scope or a child uses `x`" is a binary
  search. Only that union over a subtree was
  ever read, so the fake usage is added once, to the declaring block, and a
  block inside a block takes over its parent's list of `var`s (same list,
  same order). Debug builds check the range query against a walk of small
  subtrees.

See `docs/perf.md`.

Part 2 (resolver): `Resolver::visit_mut_class_expr` resolves the super class in
the enclosing scope and then calls `visit_mut_class` in the class's own scope,
which visits the super class a second time. The second visit finds only
identifiers that are already resolved and changes nothing, but it recurses
into nested class expressions, which do the same: `class extends class extends
…` took time exponential in the depth (24 levels: 1.5 s). The patch takes the
super class out of the class for the duration of the inner visit and puts it
back. Verified byte-identical on a sample of corpus files with `class … extends`.

Part 3 (resolver hoisting): every statement list (block, function body,
`case`) first runs a `Hoister` over its statements, which also walks the
nested blocks and `switch`es for `var`s and sloppy-mode function
declarations. A block nested `n` deep was walked once per enclosing statement
list: quadratic (`{{{…}}}`, nested `try`/`switch`). The hoister only acts on
identifiers whose syntax context is still empty, so the patch records (by
address, in `Resolver::hoisted`, while one script or module is visited) each
nested block or `switch` whose walk found no such identifier left, and later
walks skip it. A walk inside a catch body never skips (there it also records
names in `excluded_from_catch`), and the parameter of a catch clause whose
body declares nothing does not count as unresolved (every walk leaves it
alone). Not used with `handle_types`. Debug builds re-run every skipped walk
and assert that it resolves no identifier and leaves none unresolved.

Verified: Rust output (code + map) is byte-identical with and without the
patch on every unit of the benchmark corpus.

### Re-applying on an swc upgrade

1. Bump `swc_core` / `swc_ecma_preset_env` in the root `Cargo.toml` and run
   `cargo update -p swc_core`. Then look up the `swc_ecma_transforms_base`
   version in `Cargo.lock`. If you temporarily remove `[patch.crates-io]`
   first, the lockfile shows the registry version.
2. If that version already contains equivalent fixes (look for
   `can_rename` and `prepare_renaming` in `src/rename/analyzer/scope.rs`, and
   `visit_mut_class_expr` and the `Hoister` in `src/resolver/mod.rs`), delete
   this directory and the
   `[patch.crates-io]` entry. If only some are fixed, drop those parts of the
   patch.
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

Besides the nesting limit below, `parse_if_stmt` links an `else if` chain once
at its end instead of walking the chain to append each link (upstream
`adjust_if_else_clause`, quadratic in the length of the chain); every `if`
gets the same span as before.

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

`Parser::set_max_statement_nesting(n)` is a second, separate limit with the same
error, on statements alone (`parse_stmt_like` inside `parse_stmt_like`: each
statement, block and function body inside another). taintflow sets it to 2 500
(`MAX_STATEMENT_NESTING`): not for the stack but for time, see
`swc_ecma_compat_es2015` below.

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

## swc_ecma_compat_es2015 58.0.1

Upstream: crates.io `swc_ecma_compat_es2015` **58.0.1** (the version
`Cargo.lock` has for `swc_ecma_preset_env` with `swc_core = "=86.0.2"`), wired in with
`[patch.crates-io]` in the root `Cargo.toml`. The crate is unchanged apart from
`swc_ecma_compat_es2015.patch` (`src/block_scoped_fn.rs`,
`src/block_scoping/{mod,vars}.rs`, `src/destructuring.rs`, `src/generator.rs`,
`src/lib.rs` and a new `src/work_budget.rs`): performance changes, one fix and
generator-only block scoping (below).

What the patch does: the conflict analysis of block scoping (`let`/`const` to
`var`) was cubic in the nesting depth: nested `for (const a of b)` took 98 s at
1 000 levels. Four changes, same result:

- `Scope::collect_candidates` runs once per scope; `Scope::rename` used to run
  it on the whole subtree once per enclosing scope, finding nothing after the
  first time (it clears the usages it looks at).
- `Scope::can_access` searched the whole subtree for a `var` reachable through
  block scopes, looking up the enclosing scopes again at each scope of it.
  `with_scope` copies the `var`s of a block scope into its parent, so the search
  can only succeed through the scope's own `vars`; it now looks there only. A
  `debug_assert` checks every answer against the upstream search (now
  `Scope::can_access_here`).
- The lookup of a usage in all enclosing scopes (`ParentScope::get_var`) was
  quadratic: `Scope::mark_in_parents` answers it for every usage in one walk
  from the root, counting per id the enclosing scopes that have it (a block's
  `var`s are already counted in its parent). A `debug_assert` checks every
  answer against `get_var`.
- `Scope::rename_decls` walked the whole subtree of every scope that found a
  conflicting name, looking for `vars` with that name (and `symbols.contains`
  is a linear scan): quadratic when each level has a binding of its own
  (2 400 nested `for (const xi of ai)`: 91 % of 35 s). `DeclIndex` lists the
  `vars` of every scope by name, in the order of that walk (pre-order position
  of the scope, position in its `vars`), only for names that can conflict (of
  a usage that no enclosing scope declares); `rename_decls` takes the range of
  its subtree out of the list of each name. Every entry it finds is renamed
  then or already was, so each is found once. A `debug_assert` checks the ids
  and their order against the upstream walk.

Generator lowering (`generator.rs`, also used for async functions) was
quadratic in the number of labels of one function body (a label per loop,
`try`, jump target: flat code too, 8 000 sibling `for…of` in a generator took
17 s): `try_enter_label` scanned every label for each operation it wrote, and
`InvalidToLit` scanned every label reference for each one it replaced. The
first now looks the operation up in `labels_at` (the labels of each operation,
built from `label_offsets` when needed and dropped whenever a label is defined
or marked: same labels, same order); the second takes the first reference of
the label directly (every reference in `label_exprs[i]` is at position `i`, so
it is the one the scan found first). `debug_assert`s check both against the
upstream scans.

What stays quadratic in the nesting depth (upstream data structures and
algorithms, not cheap to change while keeping the output): every scope here
holds the `var`s of all its block descendants (2 500 nested blocks of 40 `var`s
each: over 10 s), destructuring's fast path (`DestructuringVisitor`) walks
every statement that holds a pattern once per enclosing statement list, top
down and again in `AssignFolder` (2 500 nested `for…of` with `[a] = b` at the
bottom: 6 s), and generator lowering calls `contains_yield` on every statement
it compiles, which walks it down to the first `yield` (nested `for…of` in a
generator, 1 200 levels: 6 s). All three spend from a work budget,
`work_budget` (new module): 16 units per `var` copied into the enclosing scope
(`with_scope`), one per node destructuring's visitor walks (spent in
`should_handle`) and one per node `contains_yield` walks (it now also stops at
the first `yield`; upstream walked on, same answer). Destructuring's nodes also
spend from a smaller budget of their own: per node they cost up to three times
as much as the others. The pass that runs out of budget stops at once:
`work_budget::spend` unwinds (`resume_unwind`, no panic hook) with
`work_budget::Exhausted`, `work_budget::catch` turns that into an `Err`, and
the half-lowered AST is discarded. The default budget is unlimited
(other users of the crate are unaffected); taintflow sets one per transform
(`stack::lowering_work`, docs/perf.md) and refuses the input as nested too
deep. The resolver also walks the enclosing scopes for every reference; the
statement nesting limit bounds it.

Also a fix (`src/destructuring.rs`, `impl_for_for_stmt`): upstream lowered every
for-in/for-of head that is not a declaration or an identifier to
`for (ref in obj) { <head> = ref; … }` and never declared `ref`. In a sloppy
script that assigned a global `ref` (and renamed a user binding `ref` out of its
way); in strict code it threw a ReferenceError. A member expression head
(`for (o.x in obj)`, `for (a[k] in obj)`) is not a pattern and is ES5 already:
it is now left as it is. A destructuring head (`for ({x: o.y} in obj)`) gets a
declared temporary, `for (var ref in obj) { ({x: o.y} = ref); … }`, as Babel
does. (For-of heads were not affected: for-of lowering runs first and assigns
the head itself.) On the corpus this changes the output of two units, both with
a member expression head.

Part 2: block scoping of generator function bodies only, for
`lowering.exclude: ["block-scoping"]`, where `let`/`const` are kept but
regenerator (`generator.rs`, run next) still hoists every declaration of a
generator body to `var`s without renaming. Two new entry points, exported
from `lib.rs`; `block_scoping()` and `block_scoped_functions()` are unchanged
(the new fields are off for them, and their visitors take the same paths):

- `generator_block_scoping(unresolved_mark)`: both visitors of
  `block_scoping` with `only_generators` set. Outside a generator function
  body (the program, ordinary functions, arrows, constructors, also when
  nested in a generator) the code is *frozen*: `BlockScoping` changes no
  declaration and no loop there, and pushes no loop scope, but still visits
  it, so a closure there that captures a loop binding of the enclosing
  generator still turns that loop's body into a function.
  `BlockScopedVars` still records every scope and usage (they decide which
  names clash), but a frozen scope's declarations are never renamed (left
  out of `DeclIndex`, and of the upstream walk its debug check compares
  with).
- `generator_block_scoped_functions()`: `block_scoped_functions` (a function
  declared in a block becomes `let f = function f() {}`) inside generator
  bodies only. Elsewhere the declaration is kept: with the `let` kept, a
  sloppy-mode block function would no longer also be a `var` of the
  enclosing function (Annex B).

Both expect async functions to be generators already (async-to-generator).

Part 3: block-scoped functions follow Annex B.3.3 (`block_scoped_fn.rs`, in
both entry points). Upstream turns a function declared in a block into
`let f = function f() {}` at the start of the block, with the binding the
resolver gave it; in sloppy mode code the resolver hoists that binding to the
enclosing function (or script), so references outside the block named it too
and block scoping renamed all of them to `_$f`: no `var f` of the function, no
global `f` for another script. Where a `let f` (or `const`, `class`,
parameter) around the block clashes, the resolver still hoists the
declaration, but binds references inside the block to that `let`.

Now, in sloppy mode code (not in a module, a class or a "use strict"
function), and also in a script the caller declares strict
(`set_strict_context`, thread-local: the resolver does not know it and
hoists as in sloppy mode code, so there Annex B never applies but the rest
below does), the references inside the block get a binding of their own, and
the declaration becomes a `let` of it, with the function named as in the
source (`let _$f = function f() {}`; a declaration that refers to its own name
is kept as upstream does, where Annex B applies):

- Annex B applies (a plain function, not a generator or async function, and
  no `let`, `const`, `class`, `using`, destructuring catch parameter or
  parameter of that name in an enclosing scope up to the function, the
  block's own `let`s included): the binding is `_$f`, `var f` is declared at
  the start of the function (after its directives) or script, and `f = _$f;`
  is put where the declaration was, so it runs each time the declaration is
  evaluated (every loop iteration). As engines do, a plain function of the
  same name declared in an enclosing block does not prevent it (a generator or
  async one does). Where block scoping is
  not applied (outside generator bodies with `generator_block_scoped_functions`)
  the declaration is kept instead: the engine does the same.
- It does not: the binding is a new `f` (`_$f` where block scoping is not
  applied), every reference inside the block that is not to a binding
  declared there is to it, references outside the block no longer name it,
  and no `var` is declared. Also where block scoping is not applied: kept, the
  declaration of a lowered async function (a plain function by then) would
  be hoisted by the engine, and so would one whose clashing `let` the renamer
  renamed. Async function declarations are recorded before lowering, by the
  start of their name (`set_async_declarations`, thread-local, set by the
  caller): not by id, which a plain function of the same name in the same
  function shares. A `let` of the
  block itself named like the function is a `for (let f of …)` head moved into
  the body by `for…of` lowering (which runs before this pass where block
  scoping is not applied); its declaration keeps its binding.

A generator or async function declared directly in a `case` clause of sloppy
mode code (upstream keeps it: once lowered it would be a plain function, which
the engine makes a `var` of the enclosing function too) is the switch's own,
hoisted to the start of its case block: `switch (d) { case 1: function* f()
{} }` becomes `{ let _$f = function* f() {}; switch (d) { case 1: } }` (also
where block scoping is not applied), with the references inside the cases to
`_$f`; the discriminant stays outside that scope.

Left as before: a name bound by an enclosing simple catch parameter (B.3.5:
the engine assigns the function's `var`, which is not the binding the resolver
gives references outside the `catch`), `arguments`, and blocks inside `with`
(the assignment would go to the object's property). Declarations that are not
directly in a block (`if (a) function f() {}`, `case` clauses, labelled
declarations of plain functions) were never changed and stay so.

### Re-applying on an swc upgrade

As for `swc_ecma_transforms_base` above: if the new version still has the
subtree search in `can_access` (or the subtree walk in `rename_decls`, or the
`var` copies in `with_scope` and the fast path of destructuring, or the label
scans and `contains_yield` of the generator, or the undeclared `ref` of a
for-in/for-of head), copy it from `~/.cargo/registry/src/*/` to
`vendor/swc_ecma_compat_es2015`, drop `.cargo-ok`, `.cargo_vcs_info.json` and
`Cargo.lock`, `cd vendor/swc_ecma_compat_es2015 && patch -p1 <
../swc_ecma_compat_es2015.patch`, regenerate the patch with `diff -ruN a/src b/src`,
run `cargo test --workspace --all-features` (debug: the `debug_assert`), the
harness runs and `bench.js --compare`.

## swc_ecma_compat_es2022 56.0.3

Upstream: crates.io `swc_ecma_compat_es2022` **56.0.3** (the version `Cargo.lock` has
for `swc_ecma_preset_env` with `swc_core = "=86.0.2"`), wired in with
`[patch.crates-io]` in the root `Cargo.toml`. The crate is unchanged apart from
`swc_ecma_compat_es2022.patch` (`src/optional_chaining_impl.rs`).

What the patch does: `(a?.b)()` calls `a.b` with `this` = `a`, like `a.b()`
(a parenthesized member reference keeps its base). Upstream lowered the callee on
its own, `(a == null ? void 0 : a.b)()`, which calls it with `this` undefined
(the global object in sloppy mode). The patch lowers a parenthesized optional
chain that ends in a member access and is the callee of a call or the tag of a
tagged template to `(… ? void 0 : _a.b.bind(_a))()`, as Babel does, and treats
`(a?.b)?.()` as `a?.b?.()` (`_a_b.call(_a)`). `(a?.b())()`, `new (a?.b)()` and
`(a?.b).call(…)` have no `this` to keep and are unchanged. Also,
`delete (a?.b)` deletes `a.b` like `delete a?.b` (upstream only lowered an
unparenthesized chain under `delete`, so the parenthesized one deleted nothing). On the corpus this
changes the output of one unit (a computed member in parentheses, called).

### Re-applying on an swc upgrade

As for the crates above: check whether the new version handles a parenthesized
callee in `OptionalChaining::visit_mut_expr`; if not, copy it from
`~/.cargo/registry/src/*/` to `vendor/swc_ecma_compat_es2022`, drop `.cargo-ok`,
`.cargo_vcs_info.json` and `Cargo.lock`, `cd vendor/swc_ecma_compat_es2022 && patch -p1 <
../swc_ecma_compat_es2022.patch`, regenerate the patch with `diff -ruN a/src b/src`,
and run `cargo test --workspace --all-features` and the addon's `npm test`
(`optional member in parentheses as callee keeps this`).
