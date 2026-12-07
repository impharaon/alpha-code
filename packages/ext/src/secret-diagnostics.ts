// DESIGN-v033-core-reliability §4.10 (#1943, #1960): the masking path's only log shape. A record names the phase, the
// error class, the source's classification and the outcome. It never carries a secret value, a path, file content, a
// command, a tool input or output, or an error message.
import type { ProtectedFiles } from "../../schema/src/codepuppy-protected-files"

export type SecretMaskPhase = "scan" | "refresh" | "begin" | "progress" | "result" | "error" | "read" | "capture" | "preview"
/** Error classes, a closed set; mapped from the error's `code`, never from its message. */
export type SecretMaskErrorCode =
  | UnreadableCode
  | "SQLITE_BUSY"
  | "SQLITE_LOCKED"
  | "SQLITE_OTHER"
  | "PARSE"
  | "UTF8"
  | "PAYLOAD_SHAPE"
  | "LOCATION_RELEASED"
  | "CAPTURE_RELEASED"
  | "HIDDEN_PRIOR"
  | "IO_OTHER"
  | "UNKNOWN"
/**
 * A protected file is named by its own classification (`CredentialProfile`, the single authority in
 * codepuppy-protected-files.ts); the sources that are no protected file keep the design's three names.
 */
export type SecretMaskSourceKind = ProtectedFiles.CredentialProfile | "shell-capture" | "tool-payload" | "unknown"
/**
 * #1994 §4.4.1: `file-fallback` — a protected file read by the token-superset scan instead of its exact grammar;
 * `file-deferred` — a credential store held by a writer past the busy timeout, its earlier values kept until it opens again;
 * `file-uncovered` — a protected file whose values could not be established (a read error, retried at the next refresh, or a
 * document this version cannot be parsed from); until it is covered, output that may print a file is hidden.
 */
export type SecretMaskOutcome = "file-unavailable" | "file-fallback" | "file-deferred" | "file-uncovered" | "call-hidden" | "capture-withheld"
export type SecretMaskDiagnostic = {
  event: "secret-mask.failed"
  phase: SecretMaskPhase
  errorCode: SecretMaskErrorCode
  sourceKind: SecretMaskSourceKind
  outcome: SecretMaskOutcome
  /** The tool's technical name, when the failing site knows it. */
  tool?: string
}

/** §4.11.1: no process can read a path that fails with one of these; it is unavailable, not a masking failure. */
export const UNREADABLE_CODES = ["ENOENT", "ENOTDIR", "EACCES", "EPERM", "ELOOP", "EISDIR", "ENAMETOOLONG"] as const
export type UnreadableCode = (typeof UNREADABLE_CODES)[number]

export function unreadableCode(cause: unknown): UnreadableCode | undefined {
  const code = cause && typeof cause === "object" ? (cause as { code?: unknown }).code : undefined
  return UNREADABLE_CODES.find((known) => known === code)
}

// A symbol from the global registry, so a failure thrown by one bundled copy of the masking modules is still read by
// another (ext ships its modules in more than one bundle).
const TAG = Symbol.for("codepuppy.secret-mask.failure")
type Tag = { errorCode?: SecretMaskErrorCode; sourceKind?: SecretMaskSourceKind }

const tagOf = (cause: unknown): Tag | undefined =>
  cause && typeof cause === "object" ? ((cause as Record<symbol, Tag | undefined>)[TAG] ?? undefined) : undefined

/** A failure the masking path raises itself; the message stays in memory and is never logged. */
export function secretMaskFailure(errorCode: SecretMaskErrorCode, message: string, sourceKind?: SecretMaskSourceKind) {
  return tagSecretFailure(new Error(message), errorCode, sourceKind)
}

/** Names the source (and optionally the class) of a failure on its way up; a tag set closer to the cause wins. */
export function tagSecretFailure(cause: unknown, errorCode?: SecretMaskErrorCode, sourceKind?: SecretMaskSourceKind) {
  const failure = cause && typeof cause === "object" ? cause : new Error("Secret masking failed")
  const previous = tagOf(failure)
  Object.defineProperty(failure, TAG, {
    value: { errorCode: previous?.errorCode ?? errorCode, sourceKind: previous?.sourceKind ?? sourceKind },
    configurable: true,
  })
  return failure
}

export function secretMaskErrorCode(cause: unknown): SecretMaskErrorCode {
  const tagged = tagOf(cause)?.errorCode
  if (tagged) return tagged
  const unreadable = unreadableCode(cause)
  if (unreadable) return unreadable
  if (!cause || typeof cause !== "object") return "UNKNOWN"
  const { code, errcode, name } = cause as { code?: unknown; errcode?: unknown; name?: unknown }
  // Node's node:sqlite reports `ERR_SQLITE_ERROR` with the SQLite result code in `errcode`; other drivers name it in `code`.
  if (code === "ERR_SQLITE_ERROR" || (typeof code === "string" && code.startsWith("SQLITE"))) {
    const primary = typeof errcode === "number" ? errcode & 0xff : undefined
    if (primary === 5 || (typeof code === "string" && code.startsWith("SQLITE_BUSY"))) return "SQLITE_BUSY"
    if (primary === 6 || (typeof code === "string" && code.startsWith("SQLITE_LOCKED"))) return "SQLITE_LOCKED"
    return "SQLITE_OTHER"
  }
  if (code === "ERR_ENCODING_INVALID_ENCODED_DATA") return "UTF8"
  if (cause instanceof SyntaxError || name === "SyntaxError") return "PARSE"
  if (typeof code === "string" && /^E[A-Z0-9]+$/.test(code)) return "IO_OTHER"
  return "UNKNOWN"
}

const TOOL_NAME = /^[A-Za-z0-9_.-]{1,128}$/

export function secretMaskDiagnostic(input: {
  phase: SecretMaskPhase
  outcome: SecretMaskOutcome
  cause: unknown
  /** The site's own source; a source named closer to the cause wins. */
  sourceKind: SecretMaskSourceKind
  tool?: string
}): SecretMaskDiagnostic {
  return {
    event: "secret-mask.failed",
    phase: input.phase,
    errorCode: secretMaskErrorCode(input.cause),
    sourceKind: tagOf(input.cause)?.sourceKind ?? input.sourceKind,
    outcome: input.outcome,
    ...(input.tool !== undefined && TOOL_NAME.test(input.tool) ? { tool: input.tool } : {}),
  }
}

export type SecretMaskDiagnose = (diagnostic: SecretMaskDiagnostic) => void

/** The ext's existing log channel (plugin.ts writes its failures with console.error under the same prefix). */
export const reportSecretMaskDiagnostic: SecretMaskDiagnose = (diagnostic) =>
  console.error(`[@codepuppy/ext] ${JSON.stringify(diagnostic)}`)
