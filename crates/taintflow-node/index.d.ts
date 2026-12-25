/** Public API of @taintflow/transform-rs. (Hand-written; the napi-generated raw binding types go to native.d.ts.) */
export interface TransformOptions {
  sourceType: 'script' | 'module';
  /** `sources[0]` of the sourcemap */
  filename: string;
  /** default true */
  sourceMap?: boolean;
  /** default false */
  wrapTryCatch?: boolean;
  /** @internal contract tests only; default "es5" */
  _lowering?: 'es5' | 'none';

  // Instrumentation options.
  /**
   * Name of the runtime global in the generated code; default `taintflow`.
   * An identifier that is not a reserved word nor one of `arguments`, `eval`,
   * `undefined`, `NaN`, `Infinity`, `globalThis` (else a `Transform` error).
   * When given, members of the runtime object (`rt.x`, `rt.f(…)`) are not
   * intercepted.
   */
  runtimeName?: string;
  /**
   * In strict code (module code, a `"use strict"` script or function, class
   * bodies), member expression and `delete` descriptions get `strict: true`.
   * Default false.
   */
  strictDescriptions?: boolean;
  /**
   * A direct `eval(a, …)` (the global `eval`, not bound in scope) is not
   * intercepted, so that it keeps the caller's scope: it becomes
   * `eval(<runtimeName>.prepareEval(a, …))`, `prepareEvalStrict` in strict
   * code. Default false.
   */
  directEval?: boolean;
  /**
   * The code runs in a strict context: all of it is strict code, as if it
   * began with `"use strict"` (no directive is added), for
   * `strictDescriptions` and `directEval`. Default false.
   */
  strictContext?: boolean;
  /**
   * An assignment to the global `location` (`location = v`, also compound,
   * `location` not bound in scope; with `classicScript` a top-level
   * `var location` is the global, `var location = v` included) becomes
   * `<runtimeName>.assignLocation(v)`, which assigns and returns `v`.
   * Default false.
   */
  assignLocation?: boolean;
  /**
   * The source is a real classic script of a page (inline without
   * `type=module`, or loaded over the network): with `assignLocation`, its
   * top-level `var location` is the global `location`. Never set it for
   * eval code, `new Function` bodies, handlers or modules. Default false
   * (a top-level `var location` is a binding).
   */
  classicScript?: boolean;
  /**
   * `for (k in o)` enumerates the object a taint wrapper stands for, its
   * keys tainted like the object, through `<runtimeName>.forInObject(o)` and
   * `<runtimeName>.forInKey(o, key)`. The output then has block-scoped
   * `const` temporaries, also with ES5 lowering. Default false.
   */
  forIn?: boolean;

  // Lowering options.
  /**
   * preset-env plugins (without `@babel/plugin-transform-`) left out of the
   * lowering. `block-scoping`: `let`/`const` kept (generator and async bodies
   * are still block scoped). `function-name`: anonymous function expressions
   * are not given a name (`var f = function () {}` stays as it is).
   * `reserved-words`: identifiers spelled like ES3-only reserved words
   * (`int`, `double`, …) are not renamed. Another name is a `Transform` error.
   */
  lowering?: { exclude?: Array<'block-scoping' | 'function-name' | 'reserved-words'> };

  // Pre-pass options.
  /**
   * Source markers: every function gets `/*tf:<scriptId>:<start>:<end>*\/`
   * first in its body (UTF-16 range of its text in `source`; the class's for
   * a class constructor). `scriptId`: 1 to 64 of `[A-Za-z0-9_-]`.
   */
  sourceMarkers?: { scriptId: string };
  /**
   * Coercion methods: the results of `toString`, `valueOf`, `toJSON` and
   * `[Symbol.toPrimitive]` methods of the source go through
   * `<runtimeName>.coercionResult(…)` (not instrumented). Default false.
   */
  coercionMethods?: boolean;
  /**
   * Dynamic import: `import(spec[, opts])` becomes a call of the global
   * `helper` (an identifier that is not a reserved word, the runtime name nor one of `arguments`,
   * `eval`, `undefined`, `NaN`, `Infinity`, `globalThis`):
   * `helper(spec, opts, "<scriptUrl>")` in a script,
   * `helper(spec, opts, import.meta.resolve)` in a module, with `opts` the
   * identifier `undefined` when absent; instrumented as any other call.
   */
  dynamicImport?: { helper: string; scriptUrl: string };

  // Post-pass options.
  /**
   * Classic scripts (ignored for modules): appended to every top-level
   * binding of the output that is not a top-level binding of the source
   * (inlined helpers, lowering temporaries, `_t<n>`), at its declaration and
   * every reference, so that the scripts of a page do not share them; a
   * top-level `let`/`const` of such bindings only becomes a `var`. Where the
   * suffixed name is taken, a number comes before the suffix. A non-empty
   * string of identifier-part characters (else a `Transform` error).
   */
  helperSuffix?: string;

  // Source options.
}
export interface TransformResult {
  code: string;
  map: string | null;
}
/**
 * Errors thrown by `transform`:
 * - `Parse`: syntax error (with `line`/`column`);
 * - `Transform`: invalid arguments (source not a string, missing/ill-typed
 *   options, an invalid option value), or input nested too deeply
 *   (message `input nesting too deep`; Babel fails on such input too, with a
 *   RangeError);
 * - `Internal`: a bug (a caught panic);
 * - `Limit`: the output exceeds an output size limit. Reserved: the addon
 *   sets no limit, so it does not occur yet.
 */
export interface TransformError extends Error {
  code: 'Parse' | 'Transform' | 'Internal' | 'Limit';
  /** Parse errors only: 1-based */
  line?: number;
  /** Parse errors only: 0-based */
  column?: number;
}
export function transform(source: string, options: TransformOptions): TransformResult;
