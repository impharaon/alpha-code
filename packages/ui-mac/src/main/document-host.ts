import { randomUUID } from "node:crypto"
import { mkdir, realpath, rename, writeFile } from "node:fs/promises"
import { isAbsolute, join, relative, sep } from "node:path"
import {
  DOCUMENT_WORK_DIR,
  documentRecord,
  type DocumentHost,
  type DocumentCaller,
  type DocumentEnvironment,
  type DocumentUserFile,
} from "../../../util/src/codepuppy-document"
import { STAGED_ATTACHMENT_PART_NAME } from "../../../ext/src/staged-attachment-part"
import { ATTACHMENT_METADATA_KEY, attachmentAbsolutePath, stagedAttachmentOf } from "../../../ext/host/shared/attachment-path"
import { engineAuthorization, type EngineConnection } from "../../../ext/host/main/engine-authorization"
import type { createDocumentRuntime } from "./document-runtime"
import { createDocumentChecks } from "../../../ext/host/main/document-checks"
import { readDocumentCheck } from "../../../ext/host/shared/document-check-records"
import { resolveDocumentArtifact } from "../../../ext/host/shared/workspace-file"
import type { documentChromium, EngineWrites } from "./document-chromium"

/**
 * Every user message of the caller's session, oldest first, through the projected message route (design §4.2 r6 R2-1): the
 * compacted part keeps its attachment parts there, unlike session.context. The route refuses a cursor together with order.
 */
async function sessionUserMessages(connection: EngineConnection, caller: DocumentCaller) {
  const messages: unknown[] = []
  for (let cursor: string | undefined; ; ) {
    const url = new URL(`/api/session/${encodeURIComponent(caller.sessionID)}/message`, connection.url)
    url.searchParams.set("type", "user")
    url.searchParams.set("limit", "200")
    if (cursor) url.searchParams.set("cursor", cursor)
    else url.searchParams.set("order", "asc")
    const response = await fetch(url, {
      headers: {
        ...(connection.password ? { authorization: engineAuthorization(connection.password) } : {}),
        "x-opencode-directory": encodeURIComponent(caller.location.directory),
      },
    })
    if (!response.ok) throw Error(`session messages returned HTTP ${response.status}`)
    const body: unknown = await response.json()
    if (!documentRecord(body) || !Array.isArray(body.data) || !documentRecord(body.cursor))
      throw Error("session messages have an unexpected shape")
    messages.push(...body.data)
    if (typeof body.cursor.next !== "string" || !body.cursor.next || body.data.length === 0) return messages
    cursor = body.cursor.next
  }
}

/**
 * The path appears as a whole path: not the tail of a longer path, nor followed by more of one. File names may be in any
 * script, so letters, marks and digits of every script continue a path (「新模板.pptx」 does not name 模板.pptx).
 */
function namesPath(text: string, path: string) {
  for (let at = text.indexOf(path); at >= 0; at = text.indexOf(path, at + 1))
    if (!/[\p{L}\p{M}\p{N}_.\-/\\]$/u.test(text.slice(0, at)) && !/^(?:[\p{L}\p{M}\p{N}_\-/\\]|\.[\p{L}\p{M}\p{N}])/u.test(text.slice(at + path.length)))
      return true
  return false
}

/** The host's record of the files the user supplied (staged attachments) or named (templatePath in a user message's text). */
function userFilesOf(messages: unknown[], caller: DocumentCaller, templatePath?: string) {
  const files: DocumentUserFile[] = []
  let named: DocumentUserFile | undefined
  const inside = templatePath && relative(caller.location.directory, templatePath)
  const forms = !templatePath ? [] : inside && !isAbsolute(inside) && !inside.startsWith("..") ? [templatePath, inside.split(sep).join("/")] : [templatePath]
  for (const message of messages) {
    if (!documentRecord(message) || message.type !== "user" || typeof message.id !== "string") continue
    const messageID = message.id as DocumentUserFile["messageID"]
    for (const file of Array.isArray(message.files) ? message.files : []) {
      if (!documentRecord(file) || file.name !== STAGED_ATTACHMENT_PART_NAME || typeof file.data !== "string") continue
      let meta: ReturnType<typeof stagedAttachmentOf>
      try {
        meta = stagedAttachmentOf({ [ATTACHMENT_METADATA_KEY]: JSON.parse(Buffer.from(file.data, "base64").toString("utf8")) })
      } catch {
        continue
      }
      if (meta) files.push({ via: "attachment", messageID, path: attachmentAbsolutePath(caller.location.directory, meta.path), size: meta.size, reader: meta.reader })
    }
    if (templatePath && typeof message.text === "string" && forms.some((form) => namesPath(message.text as string, form)))
      named = { via: "message-path", messageID, path: templatePath }
  }
  return named ? [...files, named] : files
}

/** Composition consumes launcher-resolved resources. It never guesses a Node entry or acquires a second copy. */
export function createDocumentHost(input: {
  authorize: (caller: DocumentCaller) => Promise<void> | void
  resources: () => Promise<Omit<DocumentEnvironment, "renderState" | "workRoot" | "pythonEnvironment">>
  chromium: typeof documentChromium
  /** Where the main process may write on the engine's behalf (server's engineWrites, D19). */
  writes: EngineWrites
  runtime: ReturnType<typeof createDocumentRuntime>
  documentRuntimeRoot: string
  /** This generation's engine connection, for the session message route. */
  engine: () => Promise<EngineConnection>
}) {
  const stored = createDocumentChecks({ root: input.documentRuntimeRoot, runtime: input.runtime })
  const running = new Map<Parameters<DocumentHost["chromiumRender"]>[0], AbortController>()
  const callers = new Set<string>()
  const checks = new Map<string, { caller: string; path: string; outputPath?: string; kind: string }>()
  const key = (caller: DocumentCaller) =>
    JSON.stringify([caller.location.directory, caller.location.workspaceID ?? null, caller.sessionID])
  const host: DocumentHost = {
    async pythonEnvironment(location) {
      return input.runtime.pythonEnvironment(location)
    },
    async environment(caller) {
      await input.authorize(caller)
      const directory = await realpath(caller.location.directory)
      const workRoot = join(directory, DOCUMENT_WORK_DIR)
      if (!input.writes(workRoot, "directory")) throw Error("document work root is a protected location")
      await mkdir(workRoot, { recursive: true })
      if ((await realpath(workRoot)) !== workRoot) throw Error("document work root is not owned by this workspace")
      // A new file renamed over the name: a symlink left at .gitignore is replaced, never followed (D19).
      const ignore = join(workRoot, ".gitignore")
      if (!input.writes(ignore, "file")) throw Error("document work root is a protected location")
      const temporary = join(workRoot, `.gitignore.${randomUUID()}`)
      await writeFile(temporary, "*\n", { flag: "wx" })
      await rename(temporary, ignore)
      callers.add(key(caller))
      const renderState = input.runtime.query(caller.location)
      return {
        ...(await input.resources()),
        workRoot,
        renderState,
        pythonEnvironment: await host.pythonEnvironment(caller.location),
      }
    },
    async chromiumRender(request) {
      await input.authorize(request.caller)
      if (!callers.has(key(request.caller))) throw Error("document caller did not establish its workspace")
      const archived = await readDocumentCheck(request.caller, request.checkId)
      if (archived.request.path !== request.request.path || archived.request.kind !== request.request.kind)
        throw Error("document archive identity mismatch")
      const existing = checks.get(request.checkId)
      if (
        existing &&
        (existing.caller !== key(request.caller) ||
          existing.path !== request.request.path ||
          existing.outputPath !== request.request.outputPath ||
          existing.kind !== request.request.kind)
      )
        throw Error("document check identity mismatch")
      checks.set(request.checkId, {
        caller: key(request.caller),
        path: request.request.path,
        outputPath: request.request.outputPath,
        kind: request.request.kind,
      })
      const controller = new AbortController()
      running.set(request, controller)
      try {
        return await input.chromium({ ...request, writes: input.writes }, controller.signal)
      } finally {
        running.delete(request)
      }
    },
    async defer(check) {
      await input.authorize({ location: check.location, sessionID: check.sessionID })
      const actual = await resolveDocumentArtifact(check.location.directory, check.artifact)
      if (
        !actual ||
        actual.sourceSha256 !== check.sourceSha256 ||
        actual.artifactSha256 !== check.artifact.artifactSha256
      )
        throw Error("deferred document artifact identity changed")
      await stored.defer(check)
    },
    async recordCheck(check) {
      await input.authorize(check.caller)
      await stored.recordCheck(check)
    },
    subscribeReady: stored.subscribeReady,
    subscribeRuntimeVerify: input.runtime.subscribeRuntimeVerify,
    async userFiles({ caller, templatePath }) {
      await input.authorize(caller)
      return userFilesOf(await sessionUserMessages(await input.engine(), caller), caller, templatePath)
    },
  }
  return {
    host,
    dispose: stored.dispose,
    cancelChromium: (request: Parameters<DocumentHost["chromiumRender"]>[0]) => running.get(request)?.abort(),
  }
}
