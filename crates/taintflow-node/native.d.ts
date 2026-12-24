export interface RawResult {
  code?: string
  map?: string
  /** "Parse" | "Transform" | "Internal" | "Limit" on failure. */
  errorCode?: string
  message?: string
  line?: number
  column?: number
}

/**
 * `options` is the options object of `transform` as the caller passed it:
 * job fields and options in one object, both read through the decoder
 * shared with `serve` (`taintflow::options`), which reads only the keys it
 * knows, and only own properties.
 */
export declare function transformRaw(source: string, options: object): RawResult
