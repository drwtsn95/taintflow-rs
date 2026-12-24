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
}
export interface TransformResult {
  code: string;
  map: string | null;
}
/**
 * Errors thrown by `transform`:
 * - `Parse`: syntax error (with `line`/`column`);
 * - `Transform`: invalid arguments (source not a string, missing/ill-typed
 *   options), or input nested too deeply (message `input nesting too deep`;
 *   Babel fails on such input too, with a RangeError);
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
