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

Run: `cd harness && npm install && node --test "reference/*.test.js"` (or `npm test`)
