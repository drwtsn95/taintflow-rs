# Babel reference

The Babel pipeline: `@babel/preset-env {modules:false}` (no targets), then the taintflow
babel plugin with the assignment transform, via `transformFromAstSync` with
`[assignmentsPlugin, tfPlugin]`, `compact`, `minified`, `sourceMaps`, `cloneInputAst:false`.
The reference does not wrap the code in try/catch.

- `taintflow-babel-plugin-transform-v0.0.0.tgz`, `plugin-transform-assignments.js`: taintflow's own MIT-licensed code, from the taintflow repository (https://github.com/Invizory/taintflow; fork https://github.com/drwtsn95/taintflow), `packages/taintflow-babel-plugin-transform`; MIT licence in `LICENSE-taintflow`.
- `refTransform(source, {sourceType, filename}) -> {code, map}`; throws on error.
- `refTaintOnly(source, {sourceType}) -> {code}`: plugins only, no preset-env.

Run: `cd harness && npm install && node --test "reference/*.test.js"` (or `npm test`)
