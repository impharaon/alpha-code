// ADR-041 display snapshot on OpenCode 2 (lane seams I7b): `state.metadata.codepuppyDisplay` on a tool call.
// Replaces packages/opencode/src/session/tool-display.ts and the processor.ts takeover that wrote `part.display`.
//
// Where OpenCode 2 lets a plugin write a tool call's `state.metadata` (measured, #1662 L4 first step):
//   · running   — `session.tool.progress` (live replacement metadata) from the tool context's `progress`; reached by
//                 wrapping `execute` in `tool.transform`, so it covers tools registered before the wrapper.
//   · completed — `execute.after` `result.metadata` → `session.tool.success` metadata.
//   · error     — a `Tool.Error`'s `metadata` (a denied call's error, or `execute.after` replacing `error`), merged
//                 with the last progress snapshot by the session publisher.
// The snapshot is written once per call from the facts at decision time and never overwritten (ADR-041 §4).
import { statSync } from "node:fs"
import { codepuppyBootstrap } from "../../../util/src/codepuppy-bootstrap"
import { UNATTENDED_DENIAL_KEY, type UnattendedDenial } from "../../../schema/src/codepuppy-unattended"
import { Error as ToolError } from "@opencode/plugin/promise/tool"
import { parseToolDisplaySnapshot, type ToolDisplaySnapshotV1 } from "../../../schema/src/tool-identity"
import { classifyNetFailure, engineNetFailurePath } from "../../../schema/src/codepuppy-net-failure"
import type { ToolFacts } from "./identity"
import type { CommandEnd } from "./install-approval"
import { installsSoftware } from "./software-install"
import type { PackageInstallOutcome } from "@opencode/plugin/codepuppy-package-manager"
import { INSTALL_CUT_OFF_NOTE, installOutcomeNote, NOTHING_PRODUCED_NOTE, OPERATION_REFUSED_NOTE, WRITE_APPROVED_RETRY_NOTE, WRITE_NO_RIGHT_NOTE, WRITE_REFUSED_NOTE } from "../context-injection"
import { ShellResult } from "../../../core/src/shell/result"
import { CODEPUPPY_OFFICE_CONNECTORS } from "../../host/shared/office-advisories"

export const DISPLAY_KEY = "codepuppyDisplay"

export function displaySnapshot(facts: ToolFacts): ToolDisplaySnapshotV1 {
  return parseToolDisplaySnapshot({
    identity: facts.identity,
    technicalId: facts.technicalId,
    authority: facts.authority,
    ...(facts.location ? { location: facts.location } : {}),
    ...(facts.readable ? { readable: facts.readable } : {}),
  })
}

/** Marks wrappers this module installed, so a rebuild never wraps twice. */
const WRAPPED = Symbol.for("codepuppy.policy.display")

type Progress = (update: Record<string, unknown>) => Promise<void>
type Execute = (input: unknown, context: { progress: Progress } & Record<string, unknown>) => Promise<unknown>

/** `tool.transform` body: every listed tool first reports its call's snapshot, and later progress keeps it. */
export function wrapForDisplay(
  editor: {
    list(): readonly { id: string }[]
    update(id: string, update: (tool: { execute: Execute }) => void): void
  },
  snapshotOf: (callID: string) => ToolDisplaySnapshotV1 | undefined,
  run?: (tool: string, context: Record<string, unknown>, execute: () => Promise<unknown>) => Promise<unknown>,
) {
  for (const { id } of editor.list()) {
    editor.update(id, (draft) => {
      if ((draft.execute as unknown as Record<symbol, unknown>)[WRAPPED]) return
      const inner = draft.execute
      const wrapped: Execute = async (input, context) => {
        const execute = async () => {
          const display = snapshotOf(String(context.id ?? ""))
          if (!display) return inner(input, context)
          const progress = context.progress
          await progress({ [DISPLAY_KEY]: display })
          return inner(input, { ...context, progress: (update) => progress({ ...update, [DISPLAY_KEY]: display }) })
        }
        return run ? run(id, context, execute) : execute()
      }
      Object.defineProperty(wrapped, WRAPPED, { value: true })
      draft.execute = wrapped
    })
  }
}

/**
 * `execute.after` body: the terminal state carries the snapshot whether the call completed or failed. The snapshot saved
 * for this decision always wins over a `codepuppyDisplay` the tool reported itself (review R1 #8): only Code Puppy
 * mints provenance (ADR-041 §5).
 */
export function attachTerminal(
  event:
    | { status: "completed"; result: { metadata?: Record<string, unknown> } & Record<string, unknown> }
    | { status: "error"; error: InstanceType<typeof ToolError> },
  display: ToolDisplaySnapshotV1 | undefined,
) {
  if (!display) return
  if (event.status === "completed") {
    event.result = { ...event.result, metadata: { ...event.result.metadata, [DISPLAY_KEY]: display } }
    return
  }
  // The plugin runtime can load a different SDK constructor; Core must still recognise its own error.
  const Constructor = event.error.constructor as typeof ToolError
  event.error = new Constructor({
    message: event.error.message,
    ...(event.error.error === undefined ? {} : { error: event.error.error }),
    metadata: { ...event.error.metadata, [DISPLAY_KEY]: display },
  })
}

/**
 * #1994 (AC-03 refusal half): an `execute.before` refusal — the user declined the ask, or a named deny — carries the snapshot taken before
 * the ask, so the card shows the tool and its source. A Tool error keeps its class, message, cause and other metadata (a snapshot it
 * already has wins); anything else becomes the cause of a Tool error, as the plugin host wraps it (see `groundRefusal`).
 */
export function withDisplay(error: unknown, display: ToolDisplaySnapshotV1 | undefined): unknown {
  if (!display) return error
  if (error instanceof ToolError || (typeof error === "object" && error !== null && (error as { _tag?: unknown })._tag === "Tool.Error")) {
    const failure = error as InstanceType<typeof ToolError>
    if (failure.metadata?.[DISPLAY_KEY] !== undefined) return error
    const Constructor = failure.constructor as typeof ToolError
    return new Constructor({
      message: failure.message,
      ...(failure.error === undefined ? {} : { error: failure.error }),
      metadata: { ...failure.metadata, [DISPLAY_KEY]: display },
    })
  }
  return new ToolError({ message: error instanceof Error ? error.message : String(error), error, metadata: { [DISPLAY_KEY]: display } })
}

/** OpenCode 2 的写文件工具(权限动作 `edit`);它们在引擎进程里写盘,被围栏拒时是一次带 EPERM 原因的工具错误。 */
const FILE_WRITE_TOOLS = new Set(["write", "edit", "patch"])

/** EPERM proves a refusal, including filesystem/privacy failures; it does not identify an unopened project. */
function writeWasRefused(error: unknown, depth = 0): boolean {
  if (!error || typeof error !== "object" || depth > 6) return false
  const record = error as { code?: unknown; message?: unknown; cause?: unknown; error?: unknown }
  if (record.code === "EPERM") return true
  if (typeof record.message === "string" && /\bEPERM\b/.test(record.message)) return true
  return writeWasRefused(record.cause, depth + 1) || writeWasRefused(record.error, depth + 1)
}

/**
 * The one place that decides which sentence the model gets about a refused write (design v6 §4.4, K2): the user approved
 * the folder after the fact → re-run only the failed part; the system keeps the place from this user → stop, and say so;
 * refused (no approval, or the card was declined) → stop.
 */
export function refusedWriteNote(state: WriteDecision | "refused" | undefined): string | undefined {
  return state && { approved: WRITE_APPROVED_RETRY_NOTE, "no-right": WRITE_NO_RIGHT_NOTE, refused: WRITE_REFUSED_NOTE }[state]
}
/** What is known of the place a write was refused at: the user opened it after the fact, or nobody but the system can. */
export type WriteDecision = "approved" | "no-right"
export type RefusedWriteCall = { sessionID: string; agent?: string; messageID: string; id: string }

// The closed set of error lines that name the refused object (design v6 §4.1, samples AB-P02 / AB-P06). Each captures an
// absolute path verbatim; a relative path cannot be placed (a `cd` in the command moves its base) and is not taken.
const REFUSED_LINE_FORMS: readonly RegExp[] = [
  // `<prefix>: rename <A> to <B>: Operation not permitted` (mv); a path with spaces cannot be delimited and is not taken
  /: rename (\/\S+) to (\/\S+): operation not permitted$/i,
  // `<prefix>: operation not permitted: <P>`, P to the end of the line (zsh redirection)
  /: operation not permitted: (\/.*)$/i,
  // `… Operation not permitted: '<P>'` (Python PermissionError)
  /operation not permitted: '(\/[^']*)'$/i,
  // `EPERM: operation not permitted, <call> '<P>'` (Node, Bun); a two-path call has more after the first quote
  /EPERM: operation not permitted, \w+ '(\/[^']*)'$/,
  // git: `could not lock config file <P>: …`, `cannot mkdir <P>: …`
  /(?:could not lock config file|cannot mkdir) (\/.*): operation not permitted$/i,
  // `<prefix>: <P>: Operation not permitted` (sh redirection, touch, mkdir, cp, tee, ln, sed, install): P starts at `: /`
  /: (\/.*?): operation not permitted$/i,
]

/** bash names a connection it was refused by its `/dev/tcp|udp/<host>/<port>` pseudo-path: a network denial, not a folder. */
const NETWORK_PSEUDO_PATH = /^\/dev\/(?:tcp|udp)\//
/** A script the fence refused to run: `<shell>: <P>: <interpreter>: bad interpreter: Operation not permitted`, not a write. */
const REFUSED_INTERPRETER = /: bad interpreter: operation not permitted$/i
/**
 * The shell's own refusal line: `<shell>: [line N: ]<P>: Operation not permitted`, zsh `zsh:N: operation not permitted: <P>`.
 * Measured under the production profile, it is the same line whether the shell could not open P for a redirection or could
 * not run P (`/bin/bash: /bin/ps: …` for `ps`). Every other form is a program's own write (touch, cp, mkdir, Node, …).
 */
const SHELL_OWN_LINE = /^(?:\/\S*\/)?(?:ba|z|k|da)?sh(?::\d+|: line \d+)?: /

/**
 * AB1: the absolute paths a command's own error output names as refused writes ("operation not permitted" only; EACCES
 * and ENOENT are other causes; bash's refused `/dev/tcp` connection is not a write). Raw text, no normalisation — `..` and
 * symlinks are resolved by main on disk (R6) — in first-seen order, each once. Pure: no filesystem, no messages.
 */
export function refusedWritePaths(output: string): readonly string[] {
  const paths = new Set<string>()
  for (const line of output.split(/\r?\n/)) {
    if (!/operation not permitted/i.test(line) || REFUSED_INTERPRETER.test(line)) continue
    const match = REFUSED_LINE_FORMS.map((form) => form.exec(line)).find((found) => found !== null)
    for (const path of match?.slice(1) ?? []) if (path && !NETWORK_PSEUDO_PATH.test(path)) paths.add(path)
  }
  return [...paths]
}

/**
 * The refused writes a command's output names, for the folder card. Seatbelt never lets a fenced command run a set-id program,
 * and the shell reports that in its own refusal line — the line it also prints for a refused redirection (ruling S3, 0.3.6
 * window: `/bin/ps` became a /bin card). A path only the shell's own line names, that is a set-id program (set-id and
 * executable: nothing else can be refused a run), is that refusal to run. A path a program's write line names (`touch`, `cp`,
 * …) is a write whatever its mode.
 */
export async function refusedWriteTargets(output: string): Promise<readonly string[]> {
  const written = new Set(output.split(/\r?\n/).filter((line) => !SHELL_OWN_LINE.test(line)).flatMap((line) => refusedWritePaths(line)))
  return refusedWritePaths(output).filter((path) => written.has(path) || !setIdProgram(path))
}

/** Set-id and executable: the only kind of file Seatbelt refuses a fenced command to run (ruling S3). */
function setIdProgram(path: string): boolean {
  try {
    const stat = statSync(path)
    return stat.isFile() && (stat.mode & 0o6000) !== 0 && (stat.mode & 0o111) !== 0
  } catch {
    return false
  }
}

/**
 * #2018: every refusal line is one this module already knows is not a write — the shell refused to run a set-id program
 * (`/bin/bash: /bin/ps: …`), a script's interpreter, or a `/dev/tcp|udp` connection. Such output gets the operation sentence;
 * any other refusal (a write line, a path-less line) keeps the write sentence.
 */
function onlyNonWriteRefusals(output: string): boolean {
  const lines = output.split(/\r?\n/).filter((line) => /operation not permitted/i.test(line))
  return lines.length > 0 && lines.every((line) => {
    if (REFUSED_INTERPRETER.test(line)) return true
    const named = REFUSED_LINE_FORMS.map((form) => form.exec(line)).find((found) => found !== null)?.slice(1).filter((path): path is string => !!path) ?? []
    return named.length > 0 && named.every((path) => NETWORK_PSEUDO_PATH.test(path) || (SHELL_OWN_LINE.test(line) && setIdProgram(path)))
  })
}

type GroundingEvent =
  | { tool: string; input?: unknown; status: "completed"; result: { output?: unknown; content?: unknown; metadata?: Record<string, unknown> } & Record<string, unknown> }
  | { tool: string; input?: unknown; status: "error"; error: InstanceType<typeof ToolError> }

/** The one rewrite of a failed call's message: a registered sentence after the tool's own text, class and cause kept. */
function appendErrorNote(event: Extract<GroundingEvent, { status: "error" }>, note: string) {
  const Constructor = event.error.constructor as typeof ToolError
  event.error = new Constructor({
    message: `${event.error.message}\n\n${note}`,
    ...(event.error.error === undefined ? {} : { error: event.error.error }),
    ...(event.error.metadata === undefined ? {} : { metadata: event.error.metadata }),
  })
}

/** The same for a result: the sentence goes after the content the model reads. */
function appendResultNote(event: Extract<GroundingEvent, { status: "completed" }>, note: string, fallback: string) {
  const content = event.result.content
  event.result = {
    ...event.result,
    content: Array.isArray(content)
      ? [...content, { type: "text", text: note }]
      : typeof content === "string"
        ? `${content}\n\n${note}`
        : [{ type: "text", text: fallback }, { type: "text", text: note }],
  }
}

/** Append a stop instruction without inventing a cause. This hook has no main-process open-register facts,
 * so neither a known path nor a project-relative EPERM can select the precise unopened-project snippet.
 * `decided`: after an approval of the refused folder (BR-11) the shell result gets the retry instruction.
 * Returns the sentence it appended. */
export function attachWriteDenied(event: GroundingEvent, decided: WriteDecision | undefined): string | undefined {
  if (event.status === "error") {
    if (!FILE_WRITE_TOOLS.has(event.tool) || !writeWasRefused(event.error.error ?? event.error)) return
    const note = refusedWriteNote(decided === "no-right" ? decided : "refused")!
    appendErrorNote(event, note)
    return note
  }
  if (event.tool !== "shell") return
  const output = (event.result.output as { output?: unknown } | undefined)?.output
  if (typeof output !== "string") return
  const refused = /operation not permitted/i.test(output)
  const note = !decided && refused && onlyNonWriteRefusals(output) ? OPERATION_REFUSED_NOTE : refusedWriteNote(decided ?? (refused ? "refused" : undefined))
  if (!note) return
  appendResultNote(event, note, output)
  return note
}

/** The first-party Office servers' names (the bundled registry, one copy). */
const DOCUMENT_SERVERS: ReadonlySet<string> = new Set(CODEPUPPY_OFFICE_CONNECTORS.map((connector) => connector.name))

/**
 * A first-party document tool: a tool of a bundled Office server, or the extension's own `codepuppy_document`, each only
 * with the authority Code Puppy minted from the bundled manifest (a look-alike name is not ours).
 */
function isFirstPartyDocumentTool(facts: ToolFacts): boolean {
  if (facts.authority.kind !== "codepuppy-bundled") return false
  const { source, origin, name } = facts.identity
  return (source === "mcp" && DOCUMENT_SERVERS.has(origin)) || (source === "plugin" && name === "codepuppy_document")
}

/**
 * DESIGN-v033 §4.12 (#1961): did this call end without finishing what it was asked to produce? A failed builtin
 * write/edit/patch, first-party document tool or subagent; a shell call that failed, or that completed (not in the
 * background) with the engine's own "did not finish normally" notice — timeout, signal, non-zero exit.
 */
function producedNothing(event: GroundingEvent, facts: ToolFacts): boolean {
  if (event.status === "error") return failureProducesNothing(facts)
  if (facts.identity.source !== "builtin" || facts.identity.name !== "shell") return false
  const run = event.result.metadata as { status?: unknown; exit?: number; signal?: string; timeout?: boolean; killed?: boolean } | undefined
  if (run === undefined || run.status === "running") return false
  return run.killed === true || ShellResult.notice({ exit: run.exit, signal: run.signal, timeout: run.timeout }) !== undefined
}

/** How a shell command ended; undefined while it goes on in the background. */
export function shellEnd(event: GroundingEvent, facts: ToolFacts): CommandEnd | undefined {
  if (event.status === "completed" && (event.result.metadata as { status?: unknown } | undefined)?.status === "running") return undefined
  if (event.status === "error" && event.error.metadata?.interrupted === true) return "stopped"
  return producedNothing(event, facts) ? "failed" : "worked"
}

/** The same of a background command, by what the engine tells the model of its end. */
export function backgroundShellEnd(state: string, text: string): CommandEnd {
  if (state === "cancelled") return "stopped"
  return state === "completed" && !/(?:^|\n)Exit code: [^\n]+$/.test(text) ? "worked" : "failed"
}

/** What is said of a command that installs programs: that it was stopped in the middle, where they are, and whether they can be called. */
export function installNotes(command: unknown, end: CommandEnd | undefined, installs: readonly PackageInstallOutcome[]): string[] {
  const isCutOff = end === "stopped" && installsSoftware(String(command ?? ""))
  return [...(isCutOff ? [INSTALL_CUT_OFF_NOTE] : []), ...installs.map(installOutcomeNote)]
}

/** The same, after the output of the command. */
export function attachInstallOutcome(event: GroundingEvent, end: CommandEnd | undefined, installs: readonly PackageInstallOutcome[]) {
  for (const note of installNotes((event.input as { command?: unknown } | undefined)?.command, end, installs)) {
    if (event.status === "error") appendErrorNote(event, note)
    else appendResultNote(event, note, String((event.result.output as { output?: unknown } | undefined)?.output ?? ""))
  }
}

type RequestPart = { type?: unknown; id?: unknown; name?: unknown; input?: { command?: unknown }; result?: { type?: unknown; value?: { error?: { type?: unknown; message?: unknown } } } }
type RequestMessage = { content?: unknown; constructor: new (fields: object) => unknown }

/**
 * A call that ends with its engine has no `execute.after`: the next engine settles it. So what the model has to know of an install
 * among them goes with each request.
 */
export function attachCutOffInstalls(messages: unknown[]) {
  const partsOf = (message: unknown) => { const { content } = message as RequestMessage; return Array.isArray(content) ? content as RequestPart[] : [] }
  const errorOf = (part: RequestPart) => (part.type === "tool-result" && part.name === "shell" && part.result?.type === "error" ? part.result.value?.error : undefined)
  const isCutOff = (part: RequestPart) => { const error = errorOf(part); return error?.type === "aborted" && String(error.message).startsWith("Tool execution interrupted") }
  const cutOff = new Set(messages.flatMap(partsOf).filter(isCutOff).map((part) => part.id))
  if (!cutOff.size) return
  const installs = new Set(messages.flatMap(partsOf).filter((part) => part.type === "tool-call" && cutOff.has(part.id) && installsSoftware(String(part.input?.command ?? ""))).map((part) => part.id))
  for (const [index, message] of messages.entries()) {
    const parts = partsOf(message)
    if (!parts.some((part) => isCutOff(part) && installs.has(part.id))) continue
    const content = parts.map((part) => {
      const error = errorOf(part)
      if (!isCutOff(part) || !installs.has(part.id)) return part
      return { ...part, result: { ...part.result, value: { ...part.result!.value, error: { ...error, message: `${String(error!.message)}\n\n${INSTALL_CUT_OFF_NOTE}` } } } }
    })
    const { constructor } = message as RequestMessage
    messages[index] = new constructor({ ...(message as object), content })
  }
}

/** The failed calls that leave nothing behind: builtin shell / subagent / write / edit / patch, first-party document tools. */
function failureProducesNothing(facts: ToolFacts): boolean {
  const builtin = facts.identity.source === "builtin" ? facts.identity.name : undefined
  return builtin === "shell" || builtin === "subagent" || (builtin !== undefined && FILE_WRITE_TOOLS.has(builtin)) || isFirstPartyDocumentTool(facts)
}

/**
 * ADR-038 (#1214 AC2): the engine's approval-deadline failure (`Permission.unansweredError`, marked `unanswered`), on its
 * own or as the cause of a Tool error. Its fixed text already says the call was not allowed, and the desktop card and the
 * model read it verbatim. Checked by its mark, not its class: the shipped extension has its own copy of the engine modules.
 */
function isUnansweredAsk(error: unknown): boolean {
  const marked = (value: unknown) => typeof value === "object" && value !== null && (value as { unanswered?: unknown }).unanswered === true
  return marked(error) || (typeof error === "object" && error !== null && marked((error as { error?: unknown }).error))
}

/**
 * `execute.before` refusal (design §4.12, R1 audit): a call refused before it ran — denied by name, its ask declined —
 * never reaches `execute.after`, so the refusal itself carries the nothing-produced sentence after its own reason. A Tool
 * error keeps its class, cause and metadata; anything else (the engine's decline from an ask) becomes the cause of a Tool
 * error, as the plugin host would wrap it, so the step still ends on the decline. Returns the error to throw.
 * An approval that ran out its deadline goes back untouched: see `isUnansweredAsk`.
 */
export function groundRefusal(error: unknown, facts: ToolFacts | undefined): unknown {
  if (!facts || !failureProducesNothing(facts) || isUnansweredAsk(error)) return error
  const message = (reason: string) => (reason ? `${reason}\n\n${NOTHING_PRODUCED_NOTE}` : NOTHING_PRODUCED_NOTE)
  if (error instanceof ToolError || (typeof error === "object" && error !== null && (error as { _tag?: unknown })._tag === "Tool.Error")) {
    const failure = error as InstanceType<typeof ToolError>
    const Constructor = failure.constructor as typeof ToolError
    return new Constructor({
      message: message(failure.message),
      ...(failure.error === undefined ? {} : { error: failure.error }),
      ...(failure.metadata === undefined ? {} : { metadata: failure.metadata }),
    })
  }
  return new ToolError({ message: message(error instanceof Error ? error.message : String(error)), error })
}

/**
 * `execute.after` body: the one grounding sentence a call that did not finish goes back with (design §4.12, R27). The EPERM
 * sentence (or, after an approval, the retry one) wins; otherwise the nothing-produced sentence. Never both. Returns the
 * sentence it appended — a registered static text the masking fallback keeps after its placeholder.
 */
export function attachFailureGrounding(event: GroundingEvent, decided: WriteDecision | undefined, facts: ToolFacts | undefined): string | undefined {
  const written = attachWriteDenied(event, decided)
  if (written || !facts || !producedNothing(event, facts)) return written
  if (event.status === "error" && isUnansweredAsk(event.error)) return undefined
  if (event.status === "error") appendErrorNote(event, NOTHING_PRODUCED_NOTE)
  else appendResultNote(event, NOTHING_PRODUCED_NOTE, String((event.result.output as { output?: unknown } | undefined)?.output ?? ""))
  return NOTHING_PRODUCED_NOTE
}

export const NET_FAILURE_KEY = "codepuppyNetFailure"

/**
 * `execute.after` body (#1572 AC4; v1 processor.ts failToolCall): a call that failed at the network layer carries the
 * layer and code Code Puppy's classifier attributes, read from the failure's original cause before only its message
 * survives. Only layer and code are stored; a failure the classifier does not recognise is left as it is.
 */
export function attachNetFailure(
  event:
    | { status: "completed" }
    | { status: "error"; input: unknown; error: InstanceType<typeof ToolError> },
  env: Record<string, string | undefined> = process.env,
  egressProxy: string | undefined = codepuppyBootstrap().network.egressProxy,
) {
  if (event.status !== "error" || event.error.metadata?.[NET_FAILURE_KEY] !== undefined) return
  const target = (event.input as { url?: unknown } | undefined)?.url
  const net = classifyNetFailure(event.error.error ?? event.error, engineNetFailurePath(typeof target === "string" ? target : undefined, env, egressProxy))
  if (!net) return
  const Constructor = event.error.constructor as typeof ToolError
  event.error = new Constructor({
    message: event.error.message,
    ...(event.error.error === undefined ? {} : { error: event.error.error }),
    metadata: { ...event.error.metadata, [NET_FAILURE_KEY]: net },
  })
}

/**
 * `execute.after` body (I-05 contract B, design upgrade-fewer-takeovers §4): a successful directory read carries the
 * directory card's data in 0.1.26's shape and key names (`metadata.display`, read by the frozen card's `dirDisplayOf`),
 * built from the read tool's structured listing (`DirectoryContent`); the model text and `output` are not touched. Any other call,
 * or a result that already has a `display`, is left as it is.
 */
export function attachDirectoryDisplay(event: {
  tool: string
  status: string
  input?: unknown
  result?: { output?: unknown; metadata?: Record<string, unknown> } & Record<string, unknown>
}) {
  if (event.tool !== "read" || event.status !== "completed" || !event.result) return
  const listing = event.result.output as { type?: unknown; entries?: unknown; next?: unknown } | undefined
  if (listing?.type !== "directory" || !Array.isArray(listing.entries) || event.result.metadata?.display !== undefined) return
  const entries: unknown[] = listing.entries
  if (!entries.every((entry): entry is string => typeof entry === "string")) return
  const input = (event.input ?? {}) as { path?: unknown; offset?: unknown }
  const offset = typeof input.offset === "number" && Number.isInteger(input.offset) && input.offset > 0 ? input.offset : 1
  const truncated = listing.next !== undefined
  const display = {
    type: "directory" as const,
    path: input.path,
    entries,
    offset,
    truncated,
    // 2.x does not say how many entries a truncated listing has; none is made up.
    ...(truncated ? {} : { totalEntries: offset - 1 + entries.length }),
  }
  event.result = { ...event.result, metadata: { ...event.result.metadata, display } }
}


/** Code Mode 外层成功也可能包含子调用拒绝,所以两种终态都附上同一份结构化原因。 */
export function attachUnattendedDenial(
  event: Parameters<typeof attachTerminal>[0],
  denial: UnattendedDenial | undefined,
) {
  if (!denial) return
  if (event.status === "completed") {
    event.result = { ...event.result, metadata: { ...event.result.metadata, [UNATTENDED_DENIAL_KEY]: denial } }
    return
  }
  const Constructor = event.error.constructor as typeof ToolError
  event.error = new Constructor({
    message: event.error.message,
    ...(event.error.error === undefined ? {} : { error: event.error.error }),
    metadata: { ...event.error.metadata, [UNATTENDED_DENIAL_KEY]: denial },
  })
}
