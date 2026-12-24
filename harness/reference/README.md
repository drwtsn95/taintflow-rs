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

Run: `cd harness && npm install && node --test "reference/*.test.js"` (or `npm test`)
