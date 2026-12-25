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
| `crates/taintflow-cli` | CLI `taintflow-rs` (also `taintflow-rs serve`, a framed JSON server) |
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

Errors: `Error::Parse { message, line, column }`, `Error::Transform`, `Error::Internal`
(a caught panic) and `Error::Limit`. Output limits: `opts.max_output_bytes = Some(n)` caps
the length of `out.code` in bytes; `opts.max_output_ratio = Some(r)` caps the generated
program, i.e. `out.code` without the parts every output has (hashbang line, marker
comment, `try`/`catch` wrapper), at `floor(r × source.len())` bytes, so an empty source
passes any ratio (all lengths in UTF-8 bytes; both limits apply when both are set; the
source map is not counted). The limit is enforced while code is generated: the emitter
stops at the first write past the budget, so a huge output is never built, and the call
fails with `Error::Limit`. Output exactly at the limit passes. Only the memory of the
output (code and map) is bounded this way: parsing and lowering run first and need
memory in proportion to the input. `taintflow::FEATURES` lists
what the build supports (`script`, `module`, `source-map`, `wrap-try-catch`,
`output-limit`, then one entry per option of the table below); `taintflow::VERSION`
is the crate version.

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
  runtimeName: '__rt',       // default 'taintflow' (see Options below)
});
// map is a JSON string (or null if sourceMap is false); use JSON.parse(map)
```

Only own properties of the options object are read (inherited ones, e.g. from
`Object.prototype` or a prototype object, are ignored), so a polluted prototype cannot
change the options; a class instance or `Object.assign` copy works as long as the keys
are its own.

`transform` is synchronous. Errors are thrown with `e.code` of `'Parse'` (plus 1-based
`e.line` and 0-based `e.column`), `'Transform'`, `'Internal'` or `'Limit'` (output over a
size limit; reserved: the addon sets no limit, so it does not occur yet). `'Transform'` covers
invalid arguments (a source that is not a string, a missing or ill-typed option, an
invalid option value) and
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
(docs/perf.md). With ES5 lowering, what is left quadratic in block scoping,
destructuring and generator lowering has a work budget; input that exceeds it fails
the same way, as soon as the budget is spent. Babel fails on such input too,
earlier: with a `RangeError` at a few hundred to a few thousand levels (300–2 500).

Strings cross the napi boundary as UTF-8: a lone surrogate code unit in the source
string (0xD800–0xDFFF without its pair, as JS strings allow) becomes U+FFFD in the
output, where Babel keeps it. Escape sequences such as `"\uD800"` in the source text
are plain ASCII and are kept.

CLI:

```
taintflow-rs [--module] [--filename URL] [--source-map FILE] [--wrap-try-catch]
             [--max-output-bytes N] [--max-output-ratio R] [--options JSON] [INPUT|-]
taintflow-rs serve [--max-output-bytes BYTES] [--max-output-ratio R] [--max-memory BYTES]
                   [--max-frame-bytes BYTES]
taintflow-rs --version
```

Output code goes to stdout; the map is written to `--source-map FILE`. Input that is not
valid UTF-8 is decoded with U+FFFD for every invalid sequence (as a browser decodes a
UTF-8 script). Errors go to stderr with exit code 1, an output over a limit too (message
`limit exceeded: output exceeds N bytes`). Byte counts (`BYTES`) are non-negative
integers with an optional suffix `K`, `M` or `G` (also lower case; powers of 1024: `4G` is
4 294 967 296 bytes); ratios (`R`) are decimal numbers (`200`, `1.5`), finite and ≥ 0.
`--options JSON` takes an options object (the keys of [Options](#options)), applied after
the other flags, e.g. `--options '{"runtimeName":"__rt"}'`.
`--version` prints `taintflow-rs <build version>` (below). A first argument `serve` starts the server mode (below); to
transform a file named `serve`, pass `./serve`.

### Options

The same keys are taken by the Node addon (`transform(source, options)`), the server
mode (`options` of a request) and the CLI (`--options JSON`); one decoder
(`taintflow::options`, cargo feature `json`) maps them onto `taintflow::Options` for all
three, together with the job fields `sourceType` and `filename`. A missing key, `null`
(and in the addon `undefined`) means the default; unknown keys are ignored (a client may
send options of a newer version); a known key of the wrong type is a `Transform` error
naming it by its path (`options.sourceMap must be a boolean, got a number`). The addon
reads own properties only (not inherited ones, e.g. from `Object.prototype`).
Without any of them the output is that of v1. Each option is listed in
`taintflow::FEATURES` (and the server's handshake) under the feature named here.

Output:

| key | `Options` field | type | default | feature |
|---|---|---|---|---|
| `sourceMap` | `source_map` | boolean | `true` | `source-map` |
| `wrapTryCatch` | `wrap_try_catch` | boolean | `false` | `wrap-try-catch` |

Instrumentation (the taint pass):

| key | `Options` field | type | default | feature |
|---|---|---|---|---|
| `runtimeName` | `runtime_name` | string | `taintflow` | `runtime-name` |
| `strictDescriptions` | `strict_descriptions` | boolean | `false` | `strict-descriptions` |
| `directEval` | `direct_eval` | boolean | `false` | `direct-eval` |
| `strictContext` | `strict_context` | boolean | `false` | `direct-eval-strict` |
| `assignLocation` | `assign_location` | boolean | `false` | `assign-location` |
| `classicScript` | `classic_script` | boolean | `false` | `assign-location-classic` |
| `forIn` | `for_in` | boolean | `false` | `for-in` |

- `runtimeName`: the name of the runtime global in the generated code (`intercept`,
  `Identifier`, `RValue`, `Flow.of(…).release()`, in user code and inlined helpers alike).
  An identifier (no escapes) that is not a reserved word, also not in strict code or
  modules (`let`, `static`, `yield`, `await`, `enum`, `null`, …), and none of
  `arguments`, `eval`, `undefined`, `NaN`, `Infinity`, `globalThis` (inside a function
  `arguments` is that function's own object; the non-writable globals cannot hold the
  runtime; with `globalThis` every `globalThis.x` would go uninstrumented), else a
  `Transform` error. User references to any name, `taintflow` included, are instrumented as usual.
  When the option is given (even as `taintflow`), members of the runtime object are not
  intercepted: a member expression whose object is an identifier named `runtimeName`
  (matched by name, bound or not; `__rt.x`, `__rt[k]`, also as an assignment target), and a call or `new` of such a
  member (`__rt.f(a)`, `new __rt.C(a)`; the arguments are instrumented). Without the
  option every member expression is intercepted, `taintflow.x` included (v1). The
  marker comment stays `/* taintflow:transformed */`.
- `strictDescriptions`: in strict code, the description of every member expression and
  of every `delete` gets a last property `strict: true`, so that the runtime, which
  performs assignments and deletes on behalf of the code, can throw where the original
  throws (an assignment to a frozen object, a `delete` of a non-configurable property).
  Strict code is decided on the source, as ECMAScript defines it: module code; a script
  whose directive prologue holds `"use strict"`; a function, method, getter, setter or
  arrow with a block body whose body's prologue holds it, with everything nested in it
  (the computed key of an object literal member is outside its function); everything
  inside a class (heritage, computed keys, methods, fields, static blocks). Lowering does
  not change it: code moved by lowering keeps the strictness it had in the source, and
  generated code takes that of the place it is inserted at (inlined helpers that of the
  program, the wrapper function of a lowered class is strict). Other descriptions never
  get the property; sloppy code gets nothing.
- `directEval`: a direct eval is not intercepted. Intercepted, it would be called by the
  runtime, which makes it an indirect eval: it would run in the global scope instead of
  the caller's and break code that reads or declares local names. A direct eval is a
  call whose callee is the identifier `eval` with no binding in scope (parameter,
  variable, function, catch parameter), also parenthesised (`(eval)(s)`). It becomes
  `eval(__rt.prepareEval(a, …))` with all of its arguments, which are instrumented
  as usual. The runtime receives them all, reports the sink and returns the code to
  evaluate (the instrumented text if it is a string); the extra arguments are evaluated
  in order and dropped, as `eval` drops them. `eval()` is kept as it is. Other calls are
  instrumented as before: `(0, eval)(s)`, `eval?.(s)` (indirect in ECMAScript), `o.eval(s)`, a
  bound `eval`. In strict code (decided as for `strictDescriptions`, also when that option
  is off) the call is `__rt.prepareEvalStrict(a, …)` instead, so that the runtime
  instruments the text as strict code. In the source map the `prepareEval` call maps to
  the original `eval(`. A direct eval names local bindings in a string, so in a function
  that contains one, the user's bindings keep their names when lowering adds a binding of
  the same name (`var _this = this` of a lowered arrow, `_loop`, an inlined helper): the
  generated one is renamed, as in Babel. Without a direct eval the renaming is unchanged.
  See [Direct eval and lowering](#direct-eval-and-lowering) for what lowering still
  changes.
- `strictContext`: the code runs in a strict context (for example as the body of a strict
  function a host builds): all of it is strict code, as if it began with `"use strict"`,
  for `strictDescriptions`, `directEval` and lowering (a function declared in a block
  gets no Annex B `var`). No directive is added to the text and no
  offset moves. A script is parsed as strict code, so syntax that only sloppy code
  allows is a `Parse` error, as in a strict function body: `with`, legacy octal
  literals (`010`, `08`) and escapes (`"\01"`, `"\8"`), `delete x`, duplicate
  parameter names, reserved words of strict code as names (`let`, `static`,
  `implements`, `yield`, …), assignment to or binding of `eval` and `arguments`, a
  function declaration as the clause of an `if` or a label. Otherwise, alone it changes
  nothing. It is announced by `direct-eval-strict`.
- `assignLocation`: an assignment to the global `location` navigates, and the global
  cannot be hooked at run time, so `location = v` (the identifier `location` with no
  binding in scope, also parenthesised, anywhere in an expression) becomes
  `<runtimeName>.assignLocation(v)`, `v` instrumented as usual. The runtime assigns and
  returns `v`, the value of the assignment expression (`a = location = x` gives `a` the
  value of `x`). Compound assignments are lowered first (`location += x` becomes
  `location = location + x`), and so, with ES5 lowering, are `**=`, `||=`, `&&=`, `??=`,
  destructuring targets (`[location] = a`, `({location} = o)`) and `for (location of o)`
  heads, which are then rewritten too. Unchanged: a bound `location` (parameter,
  variable, function, import), member targets (`window.location = v`,
  `location.href = v`, intercepted as usual), `location++`/`--location`, and
  `for (location in o)` heads; without lowering, also destructuring, `**=` and the
  logical assignments. Only `=` and the lowered compound forms are rewritten:
  `location++` and `for (location in o)` still assign the global directly.
  - Inside `with (o)`, `location = u` is still rewritten and navigates the global even
    if `o` has a `location` property. This is deliberate and consistent with
    `directEval`: a missed sink is worse than a wrong one.
  - In a real classic script of a page a top-level `var location` declares nothing
    new in a browser: the global object's own `location` is unforgeable, so the name
    stays the global, and `var location = u` navigates. Elsewhere it is a binding:
    strict eval code has its own variables, sloppy eval code inside a function puts
    them in the function, and a module without `import`/`export` may have been parsed
    as a script. So by default a top-level `var location` counts as a binding, and
    only with `classicScript: true` (feature `assign-location-classic`) it does not.
    The caller sets `classicScript` only for real classic scripts (inline without
    `type=module`, or loaded over the network), never for eval code, `new Function`
    bodies or handlers; whether the source really is one is the caller's
    responsibility (with the option, `'use strict'; var location; location = x`
    is rewritten even though, as strict eval code, it would not navigate). With
    `classicScript` such a `var` does not count as a binding: `var location = u` becomes `<runtimeName>.assignLocation(u);` (other
    declarators of the statement stay `var` statements, in their order; a declarator
    without initializer is dropped), and later assignments are rewritten too. In a
    `for (var …; …; …)` init this applies only when every declarator is `location`;
    a mixed list is left as it is, as is a `var location` head of a for-in without
    `forIn` and the `var` in a `catch (location)` block (which assigns the parameter;
    if that is the program's only `var location`, other assignments are not
    rewritten either). Inside functions and in modules `var location` is a binding. A
    top-level function, class, `let` or `const` named `location` is a binding too:
    browsers refuse to run such a script (`Identifier 'location' has already been
    declared`), so it is left alone.
  - With ES5 lowering, a top-level block's `let location` can become a top-level
    `var location` (unless it is renamed to avoid an outer `location`). In a classic
    script the lowered code then assigns the global in a browser, and with
    `classicScript` it is rewritten.
  - With `directEval`, eval code is instrumented as a program of its own:
    `eval("location = x")` inside a function with a local `location` is rewritten as
    if `location` were the global, since the eval program does not see the function's
    bindings.
  - With `forIn`, a `for (location in o)` head becomes an assignment of each key, which
    goes through `assignLocation` too (and so does a `for (var location in o)` head
    with `classicScript`).
- `forIn`: a tainted object is a wrapper, and `for (k in wrapper)` would enumerate the
  wrapper's own fields. With the option every `for (LEFT in RIGHT) BODY` becomes, after
  RIGHT and BODY are instrumented,

  ```js
  { const $o = RIGHT; for (const $k in rt.forInObject($o)) { LEFT = rt.forInKey($o, $k); BODY } }
  ```

  where `rt.forInObject(v)` returns the object a wrapper stands for (`v` itself
  otherwise) and `rt.forInKey(o, k)` returns `k`, tainted like `o` if `o` is a wrapper.
  - A declaration head keeps its kind inside the loop (`var k = rt.forInKey(…)`,
    `let [a, b] = …`); any other head (identifier, member, pattern) is assigned the key.
    The initializer of a sloppy `for (var k = init in o)` (Annex B) stays ahead of `$o`
    as `var k = init;`, so it is evaluated first, as before.
  - Labels stay on the loop, and the block wraps the outermost one, so `continue lbl`
    and `break lbl` keep their targets. BODY is a block of its own (a `let k` in the
    head and one in the body stay separate bindings).
  - `$o` and `$k` are block-scoped `const`s named `_tfForInObject`, `_tfForInKey`
    (numbered when the name is used anywhere in the program, or by an inner loop). They
    add no function or script bindings, and they are the only `const`s in ES5 output.
  - With ES5 lowering, generators and async functions are lowered first. A loop whose
    body suspends becomes a loop that collects the keys (`for (t in obj) keys.push(t)`),
    which is rewritten, so those keys come from the wrapped object too.
  - The completion value of a loop whose head is not a declaration can differ (as in
    the reference): the key assignment is an expression statement. It is visible only
    where a completion value is used: `eval`, the result of a script, a
    `javascript:` URL.
  - For a `let`/`const` head, RIGHT still sees the head's bindings in their temporal
    dead zone (`for (let k in k)` throws): a `let` of the names RIGHT mentions follows
    `$o`. (With ES5 lowering the head is a `var` before the taint pass, as in v1.)

Lowering (the ES5 lowering, `@babel/preset-env` without targets):

| key | `Options` field | type | default | feature |
|---|---|---|---|---|
| `lowering.exclude` | `lowering_exclude` | array of strings | `[]` | `lowering-exclude:<name>` per name |

- `lowering: {exclude: [names]}`: preset-env plugins left out of the lowering, named
  without `@babel/plugin-transform-` (as preset-env's `exclude`). A name this build does
  not know is a `Transform` error; each supported name is announced as the feature
  `lowering-exclude:<name>`. No effect with `_lowering: 'none'`. Supported:
  - `block-scoping`: `let` and `const` are kept, with their temporal dead zone (a classic
    script's top-level `let`/`const`/`class` stay lexical bindings, not properties of
    the global object); classes are still lowered to functions, bound with `let` where
    the class declaration was. Generator and async function bodies are still block
    scoped: regenerator, which lowers them, hoists every declaration of the body to the
    function level, so a block's `let t` would shadow a parameter `t` and closures
    created in a loop would share one binding. In those bodies (not in ordinary
    functions nested in them) block-scoped declarations become `var`s, renamed where
    they would clash, and loop bodies whose bindings a closure captures become
    functions, as with full lowering. A function declared in a block stays a
    declaration outside those bodies (in sloppy mode it is also a `var` of the
    enclosing function). Bindings that lowering itself declares with `let` (parameters
    moved into the body, the bindings of a destructured `for (var … of …)` head, loop
    temporaries) are `var`s, as with full lowering.

    Known differences from the source with `block-scoping` excluded:
    - Temporaries that lowering declares at the top level of a classic script stay
      `let`/`const` when they belong to a `let`/`const` of the source
      (`const [x1, y1] = arr` declares `_arr`). Without `helperSuffix`, two such scripts
      on one page collide (`Identifier '_arr' has already been declared`), as in the
      Babel reference. With a suffix per script (option `helperSuffix`, below) each
      script declares its own (`_arr$h1`, `_arr$h2`): use it for classic scripts.
    - Inside lowered generator and async bodies, `let`/`const` are `var`s: assigning a
      `const` there does not throw (as with full lowering; Babel throws through
      `_readOnlyError`), and their TDZ is not kept.
    - `typeof x` while `x` is in its TDZ gives `"undefined"` instead of throwing a
      `ReferenceError`: the instrumented `typeof` evaluates its operand through the
      runtime, which treats a failing identifier read as undeclared.
    - Parameter TDZ (`function f(a = b, b) {}`) is not kept: lowered parameters are
      `var`s, as with full lowering.
  - `function-name`: anonymous function expressions are not given the name of the
    binding they are assigned to. With the plugin, `var f = function () { return f }`
    becomes a named function expression (`function f1() {…}` here, the name renamed
    because the body uses `f`; Babel renames the outer binding to `_f` instead): a new
    binding, visible to direct `eval` in the body, and a `name` and `toString()` text
    that differ from the source's (code rebuilt from `toString()` with `new Function` or
    `eval` sees the extra name). Excluded, the function stays anonymous and the engine
    infers `name` from the binding, as for the source. This covers function expressions
    and the functions that lowering makes of arrows and object methods (`{m() {}}`
    becomes `{m: function () {}}`); the outer binding is never renamed either way.

    `name` matches the source wherever the lowered code keeps the function directly in
    the position the name is inferred from (`var`/`let`/`const` initializer, `x = …`,
    logical assignment, object literal key). Where lowering moves the function out of
    that position, `name` is `""`, with or without this exclusion (and in the Babel
    reference): defaults in destructuring and in parameters
    (`var {d = function () {}} = o`, `function g(cb = () => {})`), class fields
    (`x = () => {}`) and computed keys (`{[k]: function () {}}`, `{[k]() {}}`); a
    computed class method is named `value`. In an object literal with a computed key,
    every property from the first computed key on is lowered to
    `_define_property(_obj, "k", function () {})`, so with this exclusion each function
    there has `name === ""`: in `{m() {}, ["c" + 1]() {}, class() {}, async am() {},
    *gm() {}, kk: function () { return kk }, ar: () => 1}` only `m` keeps its name.
    Without the exclusion those functions are named after their key, which gives the
    source's `name` for `am`, `gm` and `ar` (so these regress with the exclusion) and a
    wrong one for `class` (`_class`) and `kk` (`kk1`, the body uses `kk`). Classes are still named by class lowering, not by
    this plugin: a class expression whose body refers to its binding gets a renamed
    constructor (`var K = class { m() { return K } }` has `K.name === "K1"`), and one
    with static fields is named `_class`; Babel names both after the binding (renaming
    the outer binding to `_K` in the first case). `toString()` of a lowered function shows the
    lowered text in every case.
  - `reserved-words`: identifiers spelled like a word that was reserved only in ES3
    (`abstract`, `boolean`, `byte`, `char`, `double`, `final`, `float`, `goto`, `int`,
    `long`, `native`, `short`, `synchronized`, `throws`, `transient`, `volatile`) keep
    their names. With the plugin every such binding and reference is renamed (`var int`
    becomes `var _int`, `function double() {}` becomes `function _double() {}`), top-level
    and global ones included, so a global the source declares is not there under its name
    for other scripts, `window.int`, `new Function("return int")` or direct `eval`, and a
    reference to a global defined elsewhere reads `_int`. They are ordinary identifiers in
    ES5 and later engines. Property names are not affected either way (`o.int`,
    `{int: 1}`); member and key quoting (`o["class"]`) is done by the
    member-expression-literals and property-literals plugins, which still run.
    Identifiers spelled like an ES5 keyword that lowering itself produces (a class
    assigned to the key `class` becomes `function _class() {}`) are still renamed: the
    source cannot bind such a name.

Pre-passes (on the program as parsed, before anything changes it):

| key | `Options` field | type | default | feature |
|---|---|---|---|---|
| `sourceMarkers` | `source_markers` | `{scriptId: string}` | absent | `source-markers` |
| `coercionMethods` | `coercion_methods` | boolean | `false` | `coercion-methods` |
| `dynamicImport` | `dynamic_import` | `{helper: string, scriptUrl: string}` | absent | `dynamic-import`, `dynamic-import-resolver` |

- `sourceMarkers`: source markers for `Function.prototype.toString`, so that a runtime can
  give back the original text of an instrumented function. Every function of the source
  (declarations, expressions, arrows, methods, getters, setters, class constructors) gets
  the comment `/*tf:<scriptId>:<start>:<end>*/` as the first thing in its body: before the
  first directive or statement (also before what lowering puts there: the class-call check,
  parameter defaults, field initializers, temporaries), the inner comment of an empty body,
  and for an arrow with an expression body before the returned expression (`let b = () => a`
  → `var b=function b(){return /*tf:ID:8:15*/a;};`). Async and generator functions carry it
  in the function that keeps their name, not in the generator inside. `<start>:<end>` is the
  range of the function's text in the source, in UTF-16 code units of the string the
  transform receives (a leading BOM counts as one, astral characters as two):
  `source.slice(start, end)` is what `toString` of the original function returns. For a
  class constructor it is the range of the class; for a static method the text after
  `static`. A class without a constructor first gets the default one written out,
  `constructor() { void 0 }` or, in a derived class,
  `constructor(...args) { super(...args) }`, so that the lowered class function carries the
  class's marker. Helpers inserted by
  lowering get none, nor do functions the output does not contain (an unused function in a
  comma sequence, a class method replaced by a later one of the same name). `scriptId`: 1 to
  64 characters of `[A-Za-z0-9_-]` (no `:` or `*/`), else a `Transform` error. A program
  that already carries the transformation marker gets no new markers; the markers it carries
  are kept. Without the option the output is that of v1 (no comment but the transformation
  marker). The source map maps the same code to the same places as without the option
  (columns after a marker shift by its length).
- `coercionMethods`: the results of the methods the engine and natives call to convert an
  object (`toString`, `valueOf`, `[Symbol.toPrimitive]`) or to serialise it (`toJSON`) go
  through `<runtimeName>.coercionResult(…)`, which gives back the plain value of a taint
  wrapper: a wrapper returned from `toString` would make `String(o)` throw ("Cannot convert
  object to primitive value"), and `JSON.stringify` would serialise it. A coercion method
  is a function expression, arrow or method that is the value of the key `toString`,
  `valueOf`, `toJSON` (an identifier or a string key; computed only as a string literal) or
  `[Symbol.toPrimitive]`, as an object method or property value, a class method (not a
  getter, setter or constructor; static or not) or class property value, or the right side
  of `=` to such a member (`o.toString = function () {…}`, `o["toJSON"] = () => …`,
  `o[Symbol.toPrimitive] = …`). Each `return e` of its own body (not of nested functions)
  becomes `return __rt.coercionResult(e)`, and the expression body of an arrow
  `__rt.coercionResult(e)`. Getters and setters named like a coercion method
  (`{ get toString() {…} }`) are intentionally not rewritten: such a getter returns the
  function the engine then calls, so wrapping its result would change nothing. The generated
  calls are not instrumented (their arguments are). Without `runtimeName` they name
  `taintflow` and are exempt by name, so a user call `taintflow.coercionResult(x)` is left
  alone too. Runs after the source markers,
  which stay where they are; the marker of an arrow with an expression body goes before the
  original expression, inside the call (`toJSON: () => x` →
  `toJSON:function toJSON(){return __rt.coercionResult(/*tf:ID:18:25*/x);}`). Not applied to
  a program that already carries the transformation marker. Without the option the output
  is unchanged.
- `dynamicImport`: `import(spec[, opts])` is syntax, so the instrumented code could not
  observe it; with the option it becomes a call of the global function `helper`, which
  resolves the specifier and imports it. In a classic script
  `helper(spec, opts, "<scriptUrl>")` (`scriptUrl` as a string literal, the base for
  relative specifiers), in a module `helper(spec, opts, import.meta.resolve)` (the
  module's resolver itself, not called; `scriptUrl` is not used). The helper converts and
  resolves the specifier, so a specifier whose conversion throws or that cannot be
  resolved gives a rejected promise, as a native `import()` does, after `opts` has been
  evaluated (the order of `import()`: specifier, options, then `ToString`). `opts` is the second argument as written, or the
  identifier `undefined` when the call has only a specifier, so that the helper can call
  `import(spec)` when `opts === undefined` and `import(spec, opts)` otherwise:
  `import(u)` → `__dynImport(u,undefined,"https://example.test/s.js")`. The new call (and
  the `import.meta.resolve` member) is then instrumented as any other call, its arguments
  included. Phased imports (`import.source(…)`, `import.defer(…)`) are left as they are.
  Runs after the source markers and the coercion methods (a marker before `import(…)`
  stays before the new call), and also on a program that already carries the
  transformation marker (as lowering does). Both keys are required strings; `helper` must
  be an identifier that is not a reserved word, one of `arguments`, `eval`,
  `undefined`, `NaN`, `Infinity`, `globalThis`, nor the runtime name (`taintflow` by
  default), else a `Transform` error. A spread argument (`import(...a)`, which the parser
  accepts) is a `Parse` error, like `import()` with no or three arguments. `scriptUrl` is
  not checked. The helper maps to `import` in the source map. Without the option
  `import(…)` stays as it is (see below).

Post-passes (on the instrumented program):

| key | `Options` field | type | default | feature |
|---|---|---|---|---|
| `helperSuffix` | `helper_suffix` | string | none | `isolate-helpers` |

- `helperSuffix`: classic scripts only (ignored for modules). The scripts of a page share
  one global scope, and the transform adds top-level bindings to a script: inlined
  helpers (`_class_call_check`, `_sliced_to_array`, …), lowering temporaries (`_arr`,
  `_iterator`, `_this`, …), the `_t<n>` temporaries of compound assignments, and
  block-scoped bindings of the source that lowering hoists to the top level. Without
  the option they are globals that every script of the page declares under the same
  names: one script's helper or temporary overwrites another's (a tagged template's
  cached strings, a `_t<n>` written by a script that runs between the write and the
  read of `x[f()] += 1`), and with `block-scoping` excluded a second `const _arr` is a
  SyntaxError. With it, every top-level binding of the output that is not a top-level
  binding of the source gets the suffix appended, at its declaration and every
  reference, nested functions included: `function _class_call_check$h1(…)`,
  `var _t1$h1`. If the suffixed name is already used anywhere in the program (or is a
  reserved word), the name gets a number before the suffix (`_class_call_check2$h1`).
  A top-level `let`/`const` whose declarators are all such renamed identifiers becomes
  a `var`, so the same script can run twice in one scope. Bindings of the source keep
  their names, top-level or not, with one exception: a block-scoped binding of the
  source that lowering hoists to the top level (`{ let i }` becomes `var i`) is
  suffixed like a generated one, unless the source text contains `eval` (code a direct
  `eval` runs may name it), in which case such bindings keep their names. The
  `_t<n>` temporaries are named with the suffix by the compound-assignment lowering
  itself; the renaming runs on the lowered program, before instrumentation. A non-empty string of identifier-part characters
  (letters, digits, `$`, `_`, ZWNJ/ZWJ; no escapes), else a `Transform` error, also
  for modules. Use a different suffix for each script of a page (e.g. derived from a
  hash of its URL or text); the same script loaded twice can share one.

Source: none yet.

## Server mode

`taintflow-rs serve` transforms requests read from stdin and writes responses to stdout,
one request at a time, in order, for as long as stdin stays open. It is meant to be run
as a pool of processes by a client that needs many transforms without spawning a process
for each.

**Framing.** Both directions: a 4-byte little-endian unsigned length, then that many
bytes of UTF-8 JSON (one object). Frames are not line-delimited; the JSON may contain
newlines. A request frame is at most `--max-frame-bytes` (default 1 GiB, or `--max-memory`
if smaller); a longer length is a protocol error, reported at once, before any of the
body is read (so a garbled length cannot make the server swallow later requests).

**Handshake.** On start, before reading anything, the server sends:

```json
{"type":"hello","version":"0.1.0+g654e9e009f4d","protocol":1,"features":["script","module","source-map","wrap-try-catch","output-limit","runtime-name","strict-descriptions","direct-eval","direct-eval-strict","assign-location","assign-location-classic","for-in","lowering-exclude:block-scoping","lowering-exclude:function-name","lowering-exclude:reserved-words","source-markers","coercion-methods","dynamic-import","dynamic-import-resolver","isolate-helpers"]}
```

`version` identifies the exact build: `<crate version>+g<commit>` (12 hex digits of the
git commit it was built from), plus `-dirty.<hash>` (8 hex digits of a hash of the
uncommitted changes) if files that affect the output differ from that commit. Those are
the Rust sources and manifests under `crates/` (`*.rs`, `Cargo.toml`), the workspace
`Cargo.toml` and `Cargo.lock`, `rust-toolchain.toml` and `vendor/`; changes elsewhere
(npm lockfiles, `node_modules`, the harness, docs) do not make a build dirty, so the
version does not depend on whether the addon was built first. Without git, or outside the
workspace's own repository (a source tree unpacked inside another repository does not
take that repository's commit), the version is the crate version alone; an environment
variable `TAINTFLOW_BUILD_VERSION` at build time overrides it, for packaged builds.
E.g. `0.1.0+g654e9e009f4d`. Since any change to the code or to an output-affecting option
default is a new commit, equal versions mean equal output for equal requests, so `version`
can serve as a cache key; a `-dirty` build is only as unique as its uncommitted changes,
so do not use it for caches that outlive a development session. `protocol` the framing/message format version (bumped on
incompatible changes), `features` the capabilities of this build (`taintflow::FEATURES`;
later versions add entries, so check for the ones you need rather than comparing lists):

| feature | meaning |
|---|---|
| `script`, `module` | the source types |
| `source-map`, `wrap-try-catch` | the options `sourceMap`, `wrapTryCatch` |
| `output-limit` | `--max-output-bytes`, `--max-output-ratio` (error `Limit`) |
| `runtime-name` | the option `runtimeName` |
| `strict-descriptions` | the option `strictDescriptions` |
| `direct-eval` | the option `directEval` |
| `direct-eval-strict` | `directEval` calls `prepareEvalStrict` in strict code; the option `strictContext` |
| `assign-location` | the option `assignLocation` |
| `assign-location-classic` | the option `classicScript` |
| `for-in` | the option `forIn` |
| `lowering-exclude:block-scoping` | `"block-scoping"` in the option `lowering.exclude` |
| `lowering-exclude:function-name` | `"function-name"` in the option `lowering.exclude` |
| `lowering-exclude:reserved-words` | `"reserved-words"` in the option `lowering.exclude` |
| `source-markers` | the option `sourceMarkers` |
| `coercion-methods` | the option `coercionMethods` |
| `dynamic-import` | the option `dynamicImport` |
| `dynamic-import-resolver` | its module form passes `import.meta.resolve` to the helper (`helper(spec, opts, import.meta.resolve)`); builds without it emit `helper(import.meta.resolve(spec), opts)` |
| `isolate-helpers` | the option `helperSuffix` |

Key order in any frame is not significant.

**Request.**

```json
{"id":1,"source":"…","sourceType":"script","filename":"https://example.com/a.js",
 "options":{"sourceMap":true,"wrapTryCatch":false,"runtimeName":"__rt"}}
```

- `id`: an integer (any JSON integer that fits 64 bits); echoed in the response.
- `source` (string), `sourceType` (`"script"` or `"module"`), `filename` (string,
  `sources[0]` of the map): required.
- `options` (optional object): the keys of [Options](#options) (`sourceMap`,
  `wrapTryCatch`, `runtimeName`, …), as for the Node addon. `null` means the default.
  Unknown keys are ignored, so a client may send options of a newer version; a known key
  of the wrong type, or an invalid value (a `runtimeName` that is not an identifier), is a
  `Transform` error.
- Lone surrogate escapes in `source` (`"\ud800"`, which JSON encoders write for such JS
  strings) become U+FFFD, as through the Node addon.

**Response.** `{"id":1,"code":"…","map":{…}}`: `map` is the source map as a JSON object
(not a string), or `null` when `sourceMap` is `false`. On failure:

```json
{"id":1,"error":{"code":"Parse","message":"Expected ';', '}' or <eof>","line":1,"column":2}}
```

| `code` | when | session |
|---|---|---|
| `Parse` | syntax error; `line` 1-based, `column` 0-based (only this code has them) | continues |
| `Transform` | a missing or ill-typed field, an invalid option value, input nested too deeply (`input nesting too deep`) | continues |
| `Internal` | a bug: a panic in the transform, caught | continues |
| `Limit` | output over `--max-output-bytes` / `--max-output-ratio` | continues |

**Protocol errors.** A frame that cannot be answered — a length over `--max-frame-bytes`,
truncated (end of input inside a frame), not UTF-8, not JSON, not an object, or without an integer `id` — gets an error
frame without `id` (`{"error":{"code":"Transform","message":"…"}}`), after which the
process exits with code **2** without reading further.

**stdout carries only frames.** In server mode file descriptor 1 is redirected to stderr
at startup and frames are written to a private duplicate of the original stdout, so
diagnostics of any kind (a panic message, the abort message of `--max-memory`, argument
errors, `serve --help` and `serve --version`) go to stderr and can never corrupt the
frame stream. Before the handshake (bad arguments, `--help`, `--version`) stdout stays
empty.

**Invocation.**

```
taintflow-rs serve [--max-output-bytes BYTES] [--max-output-ratio R] [--max-memory BYTES]
                   [--max-frame-bytes BYTES]
```

| flag | value | default |
|---|---|---|
| `--max-output-bytes` | `BYTES` | no limit |
| `--max-output-ratio` | `R` (decimal) | no limit |
| `--max-memory` | `BYTES`, > 0 | no cap |
| `--max-frame-bytes` | `BYTES` | 1 GiB, or `--max-memory` if smaller |

`BYTES` and `R` as for the CLI above. Example:
`taintflow-rs serve --max-memory 4G --max-output-ratio 200 --max-output-bytes 512M`.

**Exit codes.** 0: stdin closed at a frame boundary (the normal way to stop a server).
2: protocol error (above). 1: bad command-line arguments (before the handshake) or an
I/O error on stdin/stdout (e.g. the client closed the pipe). Killed by a signal: an
allocation over `--max-memory` aborts (SIGABRT); see below.

**Limits.**

- `--max-output-bytes N`: caps the length of `code` in bytes. `--max-output-ratio R`:
  caps the generated program — `code` without hashbang, marker and wrapper — at
  `floor(R × length of source)` bytes (UTF-8), so tiny and empty sources are not refused
  for the fixed parts. Instrumentation itself grows member expressions and calls many
  times over (`a.b` becomes 45 times longer); real scripts and bundles of the corpus
  grow 1-15 times (median ~10), so a ratio leaves room above that.
  Both apply; the map is not counted. Enforced while the code is generated: work stops
  at the limit, and memory for the output (code and map) stays bounded by it; parsing
  and lowering, which run first, need memory in proportion to the input. Over the
  limit: error `Limit`.
- `--max-frame-bytes BYTES`: largest request frame (default 1 GiB, or `--max-memory` if
  smaller); over it: protocol error, exit 2. The body is read into a buffer of exactly
  its length.
- `--max-memory BYTES`: caps the heap the process may have allocated at any time (live
  allocations through the global allocator; thread stacks and allocator overhead are not
  counted). An allocation over the cap aborts the process (Rust cannot recover from a
  failed allocation); the client sees the pipe close and restarts the process. Without
  the option the heap is unbounded. Code-dense input needs a heap of a few hundred times
  its size (AST, lowering, output, map): a 1 MiB source of member and call expressions
  needs between 200 and 500 MiB.
- Nesting depth is always limited (`input nesting too deep`, see above).

**Process-pool contract.** One process handles one request at a time; run several for
parallelism. Input errors (syntax errors, too deep nesting, output limits, a panic in the
transform) are answered with an error and the process keeps serving with no state carried
over. A request may still exhaust memory or take very long (output size grows with input
size; pathological input can be slow): the server has no internal timeout. The client is
expected to enforce a per-request deadline by killing the process (SIGKILL) and to start
a new one when a process exits for any reason; a request in flight when its process dies
gets no response and should be treated as failed (or retried on a fresh process). Killing
a process is always safe: it holds no state besides the request in progress.

## Build

```sh
cargo build --release                      # library and CLI (target/release/taintflow-rs)
cd crates/taintflow-node
npm ci && npm run build                    # napi build --platform --release; linux-x64 only in v1
```

Use `npm ci` (not `npm install`) for reproducible builds: it installs exactly what the
committed `package-lock.json` pins and never rewrites it.

`npm run build` runs `cargo` through napi, so `cargo` must be on `PATH` (for a rustup
install, `export PATH=$HOME/.cargo/bin:$PATH`).

Toolchain: `rust-toolchain.toml`. `swc_core` and `swc_ecma_preset_env` are pinned with `=`;
change them only together with a re-run of the benchmarks.

## Tests

```sh
cargo test --workspace --all-features
(cd crates/taintflow-node && npm test)     # node --test __test__/node.test.js
cd harness && npm ci
```

Corpus runs (the corpus, a directory of JS files and HTML pages incl. bundles from real sites, is
`$TAINTFLOW_CORPUS`; real-site bundle ids match `$TAINTFLOW_SITES_RE`, default `^sites-`.
`behaviour.js` also needs `$TAINTFLOW_RUNTIME` (a taintflow runtime bundle), optionally
`$TAINTFLOW_RUNTIME_INIT` (init script that sets up sources/sinks and `taintflow.reports`) and
`$PUPPETEER_DIR` (directory with `node_modules/puppeteer`, else `require('puppeteer')`);
`$CHROME` (path to a Chrome binary for `behaviour.js`; default: the newest build under
`~/.cache/puppeteer/chrome`); `$BENCH_ADDON` (for `bench.js`: directory holding another addon build, i.e.
`index.js` + the `.node` file, e.g. a saved baseline, see docs/perf.md; default `crates/taintflow-node`). Babel results are cached in `harness/.cache`, keyed by the reference (sha256 of the plugin tarball and the reference scripts), the unit and the options). Each script takes `[--filter re] [--limit n] [--jobs n] [--failed <report>]`
and writes `harness/out/<name>.json`. `contract.js` and `robustness.js` also take
`--options <json>`: an options object passed to both the Rust addon and the reference,
which implements each option the same way (`harness/reference/README.md`), e.g.
`node contract.js --options '{"runtimeName":"__rt"}'`:

| script | checks |
|---|---|
| `node contract.js` | on ES5 units the taint pass (`_lowering: 'none'`) equals the Babel reference plugin after normalisation |
| `node robustness.js` | where Babel instruments a unit, Rust must too: no throw, output parses, no post-ES5 syntax |
| `node behaviour.js` | in headless Chrome, console output equal for original / Babel / Rust; taint reports equal for Babel and Rust |
| `node behaviour.js --corpus [--sample n] [--jobs n] [--settle ms] [--runs n]` | differential run over the real-site bundles Babel instruments: uncaught errors (by class) and taint reports of Babel's and Rust's output, each run twice; only differences stable across both runs count |
| `node sourcemap.js` | mapped original lines of intercept calls agree with Babel's maps |
| `node markers.js [--options json]` | with `sourceMarkers`, in Node `vm` contexts: every function reachable from the globals of a classic script has, in Rust's output, a first marker whose range of the source is the original function's `toString()` (also `fixtures/markers`, without a corpus) |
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

- Without `dynamicImport`, `import()` is not intercepted, nor are its arguments (Babel
  emits invalid code for it).
- With `dynamicImport`, the generated `helper` and `undefined` identifiers refer to local
  bindings of those names where the code declares them (as in the Babel pipeline).
- `new import(x)` (also `new import(x).y`) is a `Parse` error
  ("Cannot use new with import(...)."), as in Babel and ECMAScript; `new (import(x))` and
  `new import.meta` are accepted.
- Top-level await: nodes whose operands contain `await` are not intercepted
  (the receiver of a method call is preserved).
- Only the marker comment (and, with `sourceMarkers`, the source markers) survives; other
  comments are dropped.
- Names of temporaries and the placement of their `var`s differ.
- Regex `v` flag is kept verbatim; regexes with `s`, `u` or `y` become `new RegExp(...)`.
- User top-level names are never renamed; generated helpers get fresh names instead
  (with `helperSuffix`, the suffixed names).
  (Exception: names that were reserved words in ES3, such as `int` or `double`, are
  renamed `_int` etc. by the reserved-words plugin, as everywhere; see
  `lowering.exclude` `reserved-words`.)
- A marker after a directive prologue counts as "already transformed".
- `(o?.m)(f())` is lowered to `(… : o.m.bind(o))(f())`, as Babel does: if `o.m` is
  not a function, the `TypeError` (reading `bind`) comes before `f()` is evaluated.
- With `lowering: {exclude: ["block-scoping"]}`, a function declared in a block outside
  generator and async bodies stays a function declaration; Babel with the same
  `exclude` turns it into a `let` (`if (a) { function f() {} } f()` then throws in
  sloppy mode). Inside those bodies both block-scope it as with full lowering.
- In sloppy mode code, a plain function (not a generator or async function) declared in
  a block is also a `var` of the enclosing function or script (Annex B.3.3; a global for a script), `undefined` until the
  declaration is evaluated, which assigns it: `{ function g() {} } g()` becomes
  `var g; { var _$g = function g() {}; g = _$g; } g()`, and another script sees
  `globalThis.g`. Not where a `var g` would clash with a `let`, `const`, `class` or
  parameter around the block, nor in strict mode code (also with `strictContext`) or
  modules; there the function is only the block's, also with
  `lowering.exclude: ["block-scoping"]`. A generator or async function declared in a
  `case` clause stays the switch's own. Babel's
  `transform-block-scoped-functions` renames the function (`_g`) and leaves `g()`
  outside the block unresolved. Left as before: a name bound by an enclosing simple
  catch parameter, `arguments`, and blocks inside `with`.
- With `lowering: {exclude: ["function-name"]}`, an anonymous generator function
  expression or generator method (`var g = function* () {}`, `{*m() {}}`) keeps the
  `name` the engine infers (`g`, `m`); in the Babel reference with the same `exclude`,
  regenerator names it after a temporary (`_callee`, `_callee2`, …).
- Source markers: for `class K { constructor(){} }` the marker goes inside the lowered
  constructor (`function K(){/*tf:…*/…}`), so that `toString` of `K` finds it; the Babel
  pipeline the option comes from leaves it after the function. The range of a static
  method starts after `static` (the text `toString` returns). Markers in async and
  generator functions go into the outer function, not into the generator body inside it.

Intended differences from the newer taintflow plugin (which these options follow):

- `strictDescriptions`: that plugin decides strictness on the lowered program. In a
  sloppy script it therefore gives no `strict` to the parts of a class that lowering
  moves out of the strict wrapper function: the heritage (`class D extends a.b {}`),
  computed keys (`[a.b]() {}`), static fields (`static x = a.c`) and static blocks. They
  are strict code in the original (`class K { static x = (Object.freeze(o), o.y = 1) }`
  throws), so here they get `strict: true`.

## Direct eval and lowering

With `directEval` a direct eval stays a call of `eval`, but ES5 lowering (here and in
the Babel reference alike) changes the scope that the eval code sees in a few cases:

- block scoping: a shadowed `let`/`const`, or one in a sibling block, is renamed when it
  becomes a `var` (`{ let a = 2; eval("a") }` next to an outer `a` reads the outer one);
  per-iteration loop bindings become one binding, or move into a `_loop` function;
- `this`, `arguments` and `new.target` in eval code inside an arrow or a `_loop` body
  are those of the generated function, not the enclosing ones (the lowering captures them
  only where the source names them); likewise `this` before `super()` in a derived
  constructor, and `super` in eval code (not valid in ES5 functions);
- `arguments` in eval code inside a generator or async function (the body moves into a
  state machine);
- the temporal dead zone: eval code can read a `let`/`const` (now a `var`) before its
  declaration;
- `var` and function declarations of sloppy eval code made inside an expression that
  lowering moves into a new function, e.g. `String(eval("var q = 1"))` in a lowered
  arrow or loop body, stay in that function instead of the caller;
- spread arguments (`eval(...a)`) and arguments that suspend in a lowered generator or
  async function (`eval(await s)`): lowering calls `eval` through `apply` or a temporary,
  an ordinary, intercepted call (indirect).

By design, `with (o) { eval(x) }` stays a direct eval (a call of the unbound `eval`);
if `o` has an `eval` property, that function is called with the prepared argument.
Without lowering (`_lowering: "none"`), `eval(...a)` becomes `eval(__rt.prepareEval(...a))`
as the specification of the option says; note that V8 treats a direct eval with a spread
argument as an indirect eval.

## Vendored swc patches

`swc_ecma_transforms_base` 52.0.4 is vendored with a patch that replaces a quadratic
name-clash scan in the renamer with a per-scope index, stops the resolver from
visiting a class expression's super class twice (exponential in nested `class extends`)
and from re-walking nested blocks while hoisting (quadratic).
`swc_ecma_parser` 48.1.1 is vendored with the nesting limit described above and a linear
`else if` chain; accepted input parses exactly as before. `swc_ecma_compat_es2015` 58.0.1
is vendored with a block-scoping conflict analysis that is no longer cubic in the nesting
depth (output byte-identical), and with block scoping (and block-scoped functions)
applied to generator function bodies only, for `lowering.exclude: ["block-scoping"]`, and
with block-scoped functions following Annex B.3.3 in sloppy mode code (below). `swc_ecma_compat_es2022` 56.0.3 is vendored so that
`(a?.b)()` keeps `this` = `a` when the optional chain is lowered, as in Babel. See [vendor/README.md](vendor/README.md).

## License

MIT, see [LICENSE](LICENSE). The vendored swc crates in `vendor/` are Apache-2.0
(see `vendor/LICENSE-APACHE-2.0`). The reference taintflow plugin in `harness/reference/`
is MIT (see `harness/reference/LICENSE-taintflow`).
