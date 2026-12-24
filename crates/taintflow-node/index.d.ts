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

  // Lowering options.

  // Pre-pass options.

  // Post-pass options.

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
