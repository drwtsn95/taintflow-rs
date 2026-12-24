export interface RawOptions {
  /** "script" | "module" */
  sourceType: string
  filename: string
  sourceMap?: boolean
  wrapTryCatch?: boolean
  /** Hidden (contract tests): "es5" (default) | "none". */
  lowering?: string
}

export interface RawResult {
  code?: string
  map?: string
  /** "Parse" | "Transform" | "Internal" | "Limit" on failure. */
  errorCode?: string
  message?: string
  line?: number
  column?: number
}

export declare function transformRaw(source: string, options: RawOptions): RawResult
