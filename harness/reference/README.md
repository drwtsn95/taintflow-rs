# Babel reference

The Babel pipeline: `@babel/preset-env {modules:false}` (no targets), then the taintflow
babel plugin with the assignment transform, via `transformFromAstSync` with
`[assignmentsPlugin, tfPlugin]`, `compact`, `minified`, `sourceMaps`, `cloneInputAst:false`.
The reference does not wrap the code in try/catch.

- `taintflow-babel-plugin-transform-v0.0.0.tgz`, `plugin-transform-assignments.js`: taintflow's own MIT-licensed code, from the taintflow repository (https://github.com/Invizory/taintflow; fork https://github.com/drwtsn95/taintflow), `packages/taintflow-babel-plugin-transform`; MIT licence in `LICENSE-taintflow`.
- `refTransform(source, {sourceType, filename, options}) -> {code, map}`; throws on error.
- `refTaintOnly(source, {sourceType, options}) -> {code}`: plugins only, no preset-env.
- `options`: the options object of the Rust side (`options.js`). The plugin of the tarball
  takes no options; each option is implemented in `options.js` on top of it, as the
  Rust option is specified. `sourceMap`, `wrapTryCatch` and `_lowering` concern only the
  Rust side and are dropped; any other option the reference does not implement throws,
  so that no run compares against a reference that ignored an option.

Implemented options. These are re-implementations from the option's specification on top
of the plugin of the tarball, not the code of a newer plugin release, and they have not
been compared with one; a corpus run against them checks the Rust side against that
reading of the specification.

- `runtimeName` (default: absent, the plugin unchanged).
  - Rename, by parameterised templates: a separate instance of the plugin is loaded with
    `@babel/template` wrapped so that the plugin's four templates that write the runtime
    global (`taintflow.intercept(DESCRIPTION).value`,
    `new taintflow.Identifier(() => IDENTIFIER)`, `new taintflow.RValue(EXPRESSION)`,
    `taintflow.Flow.of(TARGET).release()`) name it `runtimeName` instead. Nothing else in
    the plugin writes that identifier (the loader checks that it rewrote exactly four
    templates), and user code reaches the templates only through their placeholders, so
    user identifiers are never renamed. This is what a corpus run mainly validates.
  - Exemption, as the specification states it: members of the runtime object are not
    intercepted. The plugin's `MemberExpression`, `CallExpression` and `NewExpression`
    visitors are wrapped to skip a member whose object is an identifier named
    `runtimeName` (by name, bound or not), and a call or `new` whose callee is such a
    member; arguments and computed keys are still instrumented. Corpus code rarely
    contains such members, so this part rests on the unit tests.
  - The name is validated with `t.isValidIdentifier`, and `arguments`, `eval`,
    `undefined`, `NaN`, `Infinity` and `globalThis` are refused, as on the Rust side.
- `sourceMarkers` (`source-markers.js`): a plugin that runs before preset-env (and before
  the plugins of `refTaintOnly`) and does its work as one sub-traversal at `Program` enter,
  so it sees the original program. A class without a constructor gets
  `constructor() { void 0 }` (`constructor(...args) { super(...args) }` when it extends),
  then every Babel `Function` gets the block comment `tf:<scriptId>:<start>:<end>`: a
  leading comment of the first directive or statement of its body, the inner comment of
  an empty body, a leading comment of an arrow's expression body. The range is the
  node's (JS string indices are UTF-16 offsets), a constructor's is its class's, and a
  static method's starts after `static` and the white space and comments that follow it
  (the text `toString` returns; Babel's node starts at `static`). Nothing happens when the
  program carries the transformation marker. `scriptId` must match `^[A-Za-z0-9_-]{1,64}$`.
  `markersOf(code)` lists the markers of an output and `expectedMarkers(source)` the ones a
  source must get; the contract run compares the lists of both sides, the robustness run
  Rust's list with `expectedMarkers`. Where the reference prints each marker (lowering
  moves Babel's comments with the nodes they are attached to) is not compared.
- `coercionMethods` (`coercion-methods.js`): a plugin after the source markers' (same
  place, same kind of sub-traversal), on the original program. It finds the coercion
  methods (`ObjectMethod`/`ClassMethod` of kind `method`, `ObjectProperty`/`ClassProperty`
  values and right sides of `=` to a member that are function expressions or arrows, with
  the key `toString`, `valueOf`, `toJSON` as an identifier or string, computed only as a
  string literal, or `Symbol.toPrimitive`) and sets each `return` argument of their own
  bodies (a traversal that skips nested functions), and an arrow's expression body, to
  `<rt>.coercionResult(<arg>)`. The nodes are set directly rather than through
  `replaceWith`, which would move a source marker off the original expression and onto
  the call. The generated calls are exempt from interception: with `runtimeName` by the
  runtime-member exemption; without it the plugin (a separate instance) skips calls of
  `taintflow.coercionResult` and their callee. The robustness run lists the units where
  the two outputs have different numbers of `.coercionResult(` calls.
- `dynamicImport` (`dynamic-import.js`): a plugin after the coercion methods' whose
  `CallExpression` visitor (on enter) runs in the main traversal of the first transform,
  before preset-env's plugins for the same node. A call with the callee `Import` becomes
  `helper(spec, opts, "<scriptUrl>")` in a script and `helper(spec, opts, import.meta.resolve)`
  in a module (the program's `sourceType`), `opts` being the second argument as written or
  the identifier `undefined`; through `replaceWith`, which keeps a source marker on the new
  call. It does not check the transformation marker. `helper` is validated as `runtimeName`
  is and must differ from the runtime name (`taintflow` by default), `scriptUrl` must be a
  string; a spread argument throws. The robustness run lists the units where the two outputs
  have different numbers of references to the helper.
- `strictDescriptions` (default: false). In strict code, the plugin's `MemberExpression`
  visitor, and its `UnaryExpression` visitor for `delete`, add a last property
  `strict: true` to the description they produce. Strict code follows ECMAScript and is
  decided on the source: `strictCode` parses it and records the program's strictness
  (module, or a `"use strict"` directive) and the source ranges of classes and of
  functions with a `"use strict"` directive (for an object literal member, from the end
  of its key). A node of the lowered program is strict if the program is, if it is inside
  a function of the lowered program with a `"use strict"` directive (the strict wrapper
  function of a lowered class; a computed key of an object member is not inside its
  function, unlike in Babel's `path.isInStrictMode()`), or if the nearest node at or
  above it with a source position (`loc`, which lowering keeps on clones) lies
  entirely in a recorded range; program-level code without a position (helpers) follows the
  program. The ranges reach the plugin as its `strictCode` option (`taintflowItem` in
  `options.js`). Strictness read off the lowered program alone would leave the class
  parts that lowering moves out of the wrapper (heritage, computed keys, static fields and
  blocks) sloppy, which they are not in the original. ES5 units (the contract run)
  contain no classes, so there the rule reduces to directives and modules.
- `directEval` (default: false). The plugin's `CallExpression` visitor is wrapped: a call
  whose callee is the identifier `eval` with no binding in scope (`path.scope.getBinding`;
  `(eval)(x)` counts, as Babel drops the parentheses) is not intercepted. On exit, after
  the plugin instrumented its arguments, they become the arguments of
  `<runtimeName>.prepareEval(…)` (default runtime `taintflow`), which is the call's single
  argument; the node is changed in place, so the new call is not visited again. `eval()`
  stays as it is. Optional calls (lowered by preset-env into a call of `(0, eval)`),
  `(0, eval)(x)`, members named `eval` and a bound `eval` stay ordinary calls.
  In strict code (decided as for `strictDescriptions`, from the same `strictCode`
  option, which is passed with `directEval` too) the function is `prepareEvalStrict`.
  Babel's renaming already keeps user names next to generated bindings.
- `strictContext` (default: false): `strictCode` treats the whole program as strict, as if
  it began with `"use strict"`, without adding the directive. The source is parsed with
  Babel's `strictMode`, so syntax that only sloppy code allows (`with`, legacy octal
  literals and escapes, `delete x`, duplicate parameters, `let` or `static` as a name,
  assignment to `eval` or `arguments`, …) is a syntax error.

- `assignLocation` (default: false). An `AssignmentExpression` visitor is added: on exit,
  `location = v` whose target is the identifier `location` with no binding in scope
  (`path.scope.getBinding`) becomes `<runtimeName>.assignLocation(v)` (default runtime
  `taintflow`), `v` already instrumented; compound forms arrive as
  `location = location op x` from the assignments plugin. The node is changed in place,
  so the call is not visited again. Bound `location`, member targets, patterns, updates
  and `for…in` heads are left alone. With `classicScript: true` (only for a script), a program-scope `var location`
  is the global (unless each of its declarations is in a `catch (location)` block); a
  `VariableDeclaration` visitor turns `var …, location = v, …` into the other
  declarators as `var` statements and `<runtimeName>.assignLocation(v);`, spliced into the
  statement list in place (or a block where a single statement stands; in a `for` init
  only when every declarator is `location`).

- `forIn` (default: false). A `ForInStatement` visitor is added: on exit, after RIGHT
  and BODY were instrumented, the loop with its labels becomes
  `{ const $o = RIGHT; LABELS for (const $k in <runtimeName>.forInObject($o)) { LEFT = <runtimeName>.forInKey($o, $k); BODY } }`,
  `$o` and `$k` from `scope.generateUidIdentifier("tfForInObject")` and
  `("tfForInKey")`. For a `let`/`const` head, `let <names>;` of the head's names that
  RIGHT mentions follows `$o` (temporal dead zone). A declaration head keeps its kind; an Annex B initializer is kept
  ahead of `$o` as `var k = init;`; any other head is assigned (with `assignLocation`,
  the global `location` goes through `assignLocation`). BODY is its block or is put in
  one (`;` becomes `{}`). The node of the outermost label (or of the loop) is changed in
  place, so nothing generated is visited. `lib/es5check.js` accepts these two `const`s
  in ES5 output.

`conformance.test.js` checks the accept/reject verdicts of the parser conformance
fixture (`crates/taintflow/tests/fixtures/parser_conformance.json`, which the Rust test
`parser_conformance` runs through `transform`) against V8 (`vm.Script`,
`vm.SourceTextModule`) and Babel's parser.

- `lowering` (`{exclude: [names]}`; default: absent, full lowering). Implemented names:
  `block-scoping`, `function-name`, `reserved-words` (another name throws).
  - preset-env's own `exclude` option, with `transform-<name>`.
  - With `block-scoping`: `generator-body-scoping.js`, a plugin run together with
    preset-env (plugins come before presets in the same traversal), applies
    `@babel/plugin-transform-block-scoping` (the copy preset-env depends on) to the
    body of each generator and async function when the traversal enters it, before
    preset-env's plugins change anything inside, skipping the functions nested in it;
    a nested generator or async function gets its own run when the traversal reaches
    it. Regenerator hoists the declarations of those bodies to `var`s without renaming
    them, so without this a block-level `let` would shadow a parameter or outer binding
    in the whole function, and loop closures would share one binding.
  - Known difference from the Rust side: preset-env's `transform-block-scoped-functions`
    still turns a function declared in a block into a `let` everywhere, so in sloppy
    mode `if (a) { function f() {} } f()` throws; the Rust side applies it only inside
    generator and async bodies and otherwise keeps the declaration.
  - Known difference from the Rust side with `function-name`: regenerator still names an
    anonymous generator function expression or generator method after a temporary
    (`var g = function* () {}` gives `g.name === "_callee"` or `_callee2`, …); the Rust
    side leaves it anonymous, so the engine infers `g`.
  - With `reserved-words`, both sides keep every identifier. Without it they rename
    differently (not a property of the option): Babel renames only bindings and their
    references, but also strict-mode reserved words (`var static` becomes `_static`);
    the Rust side renames only the ES3-only words, but also references to globals
    (`return final` becomes `return _final`). Babel quotes object keys spelled like such
    a word (`{"int": 1}`), the Rust side does not; the two are equivalent.

- `helperSuffix` (default: absent). `helper-suffix.js`; classic scripts only (ignored
  for modules).
  - A plugin run first (before the lowering plugins and preset-env, on `Program` enter)
    records the names of the program-scope bindings of the source; if the source text
    contains `eval`, the names of its bindings in every scope (code a direct `eval` runs
    may name a block binding that lowering hoists to the program scope: it keeps its
    name, as on the Rust side).
  - In the instrumentation traversal, a plugin run before the assignment transform (on
    `Program` enter, on the lowered program) renames every program-scope binding whose
    name was not recorded, at its declaration and every identifier that resolves to it
    (as `scope.rename` would, in one traversal for all), to `<name><suffix>`, or
    `<name><n><suffix>` (n = 2, 3, …) if an identifier of the program already has that
    name or it is a reserved word. A plugin run after the taintflow plugin (on `Program`
    exit) renames the assignment transform's program-level temporaries (`_a`, …) the same
    way, as the Rust side does with its `_t<n>`; they are uids, unique in the program, so
    a walk of the AST by name is enough (no scope analysis of the much larger
    instrumented program).
  - A program-level `let`/`const` whose declarators are all identifiers renamed this
    way becomes `var` (decided by "was renamed", not by the name's ending).
  - The suffix must be a non-empty string of identifier-part characters
    (`t.isValidIdentifier("a" + suffix)`), as on the Rust side.
  - Corpus runs: with the option, robustness also checks each classic script's Rust
    output with `lib/isolation.js` (every top-level binding not in the source has the
    suffix, no top-level `let`/`const` of such bindings only, no source top-level name
    lost, and no name that only the renaming could have left undeclared). Contract runs
    compare after normalisation, where suffixed names are temporaries like any other
    name absent from the input.

Run: `cd harness && npm install && node --test "reference/*.test.js"` (or `npm test`)
