import { readExecutionFile } from "./execution"
import { createHash, randomUUID } from "node:crypto"
import { mkdir, realpath, rm, writeFile } from "node:fs/promises"
import { isAbsolute, join, relative, sep } from "node:path"
import { homedir } from "node:os"
import {
  documentCheckRoot,
  readDocumentCheck,
  writeDocumentRecord,
  type DocumentCheckIdentity,
} from "../../ui-mac/src/shared/document-check-records"
import { SessionMessage } from "@opencode/schema/session-message"
import {
  DOCUMENT_PREVIEW_JOB_PREFIX,
  DOCUMENT_WORK_DIR,
  documentRecord,
  isConvertPdfInput,
  type ConvertPdfResult,
  isExcelRecalculateResult,
  isRenderRequest,
  type DocumentCaller,
  type DocumentHost,
  type DocumentArtifactRecord,
  type RenderRequest,
  type RenderResult,
  type RenderPage,
  type RenderTemplateSource,
  type DocumentKind,
  type DocumentUserFile,
} from "../../util/src/codepuppy-document"
import {
  resolveWorkspaceFile,
  resolveDocumentArtifact,
  documentContainerKind,
  documentPngInfo,
} from "../../ui-mac/src/shared/workspace-file"
import { readDocumentAssets } from "../../ui-mac/src/shared/document-resources"
import { prepareDocumentProfile } from "../../ui-mac/src/shared/document-runtime-fonts"
import { runDocumentPython } from "./document-process"

type TemplateCandidate = { source: "bundled" | "user"; path: string; sha256: string; supplied?: Extract<RenderTemplateSource, { source: "user" }>["supplied"] }

/** The receipt's template from the renderer's chosen candidate index; anything else is no source. */
function templateSource(candidates: TemplateCandidate[], chosen: unknown): RenderTemplateSource | null {
  if (!documentRecord(chosen) || !Number.isSafeInteger(chosen.index)) return null
  const candidate = candidates[Number(chosen.index)]
  if (!candidate) return null
  if (candidate.source === "user")
    return candidate.supplied ? { source: "user", path: candidate.path, sha256: candidate.sha256, supplied: candidate.supplied } : null
  return typeof chosen.id === "string" && chosen.id && typeof chosen.version === "string" && chosen.version
    ? { source: "bundled", id: chosen.id, version: chosen.version, path: candidate.path, sha256: candidate.sha256 }
    : null
}

const READER_KIND: Partial<Record<Extract<DocumentUserFile, { via: "attachment" }>["reader"], DocumentKind>> = { word: "docx", powerpoint: "pptx" }

/**
 * The user template candidates of a Word/PPT render: only files the host recorded for this session (attachments, or a path
 * named in a user message). `templatePath` selects one of them; without it every attachment of the kind, newest first.
 */
async function userTemplates(
  host: DocumentHost,
  caller: DocumentCaller,
  request: RenderRequest,
  artifact: { dev: number; ino: number },
  diagnostics: string[],
): Promise<TemplateCandidate[]> {
  let files: DocumentUserFile[]
  try {
    files = await host.userFiles({ caller, ...(request.templatePath ? { templatePath: request.templatePath } : {}) })
  } catch (error) {
    diagnostics.push("this session's user files could not be read, so no user template was checked: " + (error instanceof Error ? error.message : String(error)))
    return []
  }
  const resolve = (path: string) => resolveWorkspaceFile(caller.location.directory, relative(caller.location.directory, path).split(sep).join("/"))
  const same = (a: ReturnType<typeof resolve>, b: ReturnType<typeof resolve>) => a.ok && b.ok && a.file.dev === b.file.dev && a.file.ino === b.file.ino
  let chosen = files.filter((file) => file.via === "attachment" && READER_KIND[file.reader] === request.kind).reverse()
  if (request.templatePath) {
    const target = resolve(request.templatePath)
    const attachment = files.find((file) => file.via === "attachment" && same(resolve(file.path), target))
    chosen = attachment ? [attachment] : files.filter((file) => file.via === "message-path" && file.path === request.templatePath).slice(-1)
    if (!chosen.length)
      diagnostics.push(`templatePath ${request.templatePath} is neither an attachment of this session nor named in a user message, so it is not a user template`)
  }
  const candidates: TemplateCandidate[] = []
  for (const file of chosen) {
    const resolved = resolve(file.path)
    if (!resolved.ok) {
      diagnostics.push(`user template ${file.path} was not checked: ${resolved.code}`)
      continue
    }
    if (resolved.file.dev === artifact.dev && resolved.file.ino === artifact.ino) {
      diagnostics.push(`user template ${file.path} is the file being rendered, so it is not a template`)
      continue
    }
    if (file.via === "attachment" && resolved.file.size !== file.size) {
      diagnostics.push(`attachment ${file.path} changed since it was attached (${resolved.file.size} bytes, recorded ${file.size}), so it is not a user template`)
      continue
    }
    let bytes: Buffer
    try {
      bytes = await readExecutionFile(resolved.file.abs)
    } catch (error) {
      diagnostics.push(`user template ${file.path} could not be read, so it was not checked: ${error instanceof Error ? error.message : String(error)}`)
      continue
    }
    candidates.push({
      source: "user",
      path: resolved.file.abs,
      sha256: createHash("sha256").update(bytes).digest("hex"),
      supplied: { via: file.via, messageID: file.messageID },
    })
  }
  return candidates
}

export function createDocumentRenderer(input: {
  host: DocumentHost
  chromium: (input: Parameters<DocumentHost["chromiumRender"]>[0], signal: AbortSignal) => Promise<RenderResult>
  assets: string
  documentRuntimeRoot: string
  renderScript: string
  recalculateScript: string
  execute?: (
    jobRoot: string,
    python: string,
    signal: AbortSignal,
  ) => Promise<{ stdout: string; stderr: string; exitCode: number }>
}) {
  return async (
    caller: DocumentCaller,
    request: RenderRequest,
    checkId?: string,
    revision: 0 | 1 = 0,
    signal: AbortSignal = new AbortController().signal,
  ): Promise<RenderResult> => {
    // Business validation happens before filesystem calls or environment acquisition.
    if (
      !isRenderRequest(request) ||
      (revision !== 0 && revision !== 1) ||
      (checkId !== undefined && (typeof checkId !== "string" || !checkId))
    )
      return { status: "failed", code: "invalid-input", detail: "invalid document render parameters" }
    if (revision === 1 && !checkId)
      return { status: "failed", code: "invalid-input", detail: "revision 1 requires its original checkId" }
    let previous: DocumentCheckIdentity | undefined
    if (checkId) {
      try {
        previous = await readDocumentCheck(caller, checkId)
      } catch {
        // The tool allocates checkId (design §4.4); an unknown one is still rejected, but the detail is what the model needs
        // to recover on its next call.
        return {
          status: "failed",
          code: "invalid-input",
          detail:
            "unknown checkId: the tool assigns it. For the first render of a file, omit checkId and revision; reuse the returned receipt.checkId only for its revision 1 correction render in this session",
        }
      }
      if (
        previous.request.path !== request.path ||
        previous.request.kind !== request.kind ||
        previous.request.outputPath !== request.outputPath
      )
        return { status: "failed", code: "invalid-input", detail: "document artifact identity changed" }
    }
    let artifact: DocumentArtifactRecord | undefined
    const failed = async (
      code: Extract<RenderResult, { status: "failed" }>["code"],
      detail: string,
    ): Promise<RenderResult> => {
      const current = artifact
        ? await resolveDocumentArtifact(caller.location.directory, artifact).catch(() => undefined)
        : undefined
      return { status: "failed", code, detail, ...(current ? { artifact: current } : {}) }
    }
    const controller = new AbortController()
    const timer = setTimeout(() => controller.abort(), 178_000)
    const combined = AbortSignal.any([signal, controller.signal])
    let deadline: ReturnType<typeof setTimeout> | undefined
    const id = checkId ?? randomUUID()
    const operation = async (): Promise<RenderResult> => {
      try {
        const rel = relative(caller.location.directory, request.path).split(sep).join("/")
        const source = resolveWorkspaceFile(caller.location.directory, rel)
        if (!source.ok) return { status: "failed", code: "source-missing", detail: source.code }
        const bytes = await readExecutionFile(source.file.abs)
        if (!["html", "design"].includes(request.kind)) {
          try {
            if ((await documentContainerKind(bytes)) !== request.kind)
              return {
                status: "failed",
                code: "invalid-input",
                detail: "requested kind does not match the source container",
              }
          } catch (error) {
            return {
              status: "failed",
              code: "invalid-input",
              detail: error instanceof Error ? error.message : String(error),
            }
          }
        }
        const digest = createHash("sha256").update(bytes).digest("hex")
        if (request.kind !== "design")
          artifact = {
            checkId: id,
            kind: request.kind,
            sourcePath: source.file.abs,
            sourceSha256: digest,
            artifactPath: source.file.abs,
            artifactSha256: digest,
          }
        const environment = await input.host.environment(caller)
        if (combined.aborted) throw Error("document rendering timeout")
        const work = join(caller.location.directory, DOCUMENT_WORK_DIR)
        if ((await realpath(environment.workRoot)) !== (await realpath(work)))
          throw Error("document work root does not match the Location")
        if (
          (previous?.correctionSha256 && (revision !== 1 || previous.correctionSha256 !== digest)) ||
          (revision === 0 && previous?.originalSha256 && previous.originalSha256 !== digest)
        )
          return failed("source-changed", "the single correction round requires revision 1 and cannot be repeated")
        const identity = {
          ...previous,
          caller: {
            location: {
              directory: caller.location.directory,
              ...(caller.location.workspaceID ? { workspaceID: caller.location.workspaceID } : {}),
            },
            sessionID: caller.sessionID,
          },
          request,
        }
        const archive = await documentCheckRoot(caller, id)
        await writeDocumentRecord(join(archive, "identity.json"), identity)
        const renderId = randomUUID()
        const job = join(work, id, String(revision), renderId)
        if (request.kind === "html" || request.kind === "design") {
          const result = await input.chromium(
            { caller, checkId: id, revision, request, sourceSha256: digest },
            combined,
          )
          if (result.status === "rendered")
            await writeDocumentRecord(join(archive, "identity.json"), {
              ...identity,
              ...(revision === 0
                ? { originalSha256: result.receipt.sourceSha256 }
                : { correctionSha256: result.receipt.sourceSha256 }),
            })
          return result
        }
        if (
          createHash("sha256")
            .update(await readExecutionFile(source.file.abs))
            .digest("hex") !== digest
        )
          return failed("source-changed", "source changed while resolving the document environment")
        if (request.kind !== "pdf" && environment.renderState.phase !== "ready") {
          const record = artifact!
          await input.host.defer({
            id,
            location: caller.location,
            sessionID: caller.sessionID,
            notificationID: SessionMessage.ID.create(),
            request,
            sourceSha256: digest,
            artifact: record,
            revision,
            state: "waiting-runtime",
          })
          return { status: "pending", checkId: id, artifact: record, runtime: environment.renderState }
        }
        const diagnostics: string[] = []
        const calculated = request.kind !== "xlsx" ? undefined : await (async () => {
          try {
            const output = await runDocumentPython({
              operation: "recalculate",
              python: environment.python,
              script: input.recalculateScript,
              directory: caller.location.directory,
              path: source.file.abs,
              environment: environment.pythonEnvironment,
            }, combined)
            if (output.exitCode !== 0) throw Error(output.stderr || "Excel calculation exited without a receipt")
            const result: unknown = JSON.parse(output.stdout)
            if (!isExcelRecalculateResult(result)) throw Error("Excel calculation did not produce a receipt")
            return result
          } catch (error) {
            diagnostics.push("Excel recalculation did not complete: " + String(error))
          }
        })()
        if (isExcelRecalculateResult(calculated) && calculated.status !== "recalculated") {
          if (calculated.status === "pending") {
            const artifact = await resolveDocumentArtifact(caller.location.directory, {
              checkId: id,
              kind: request.kind,
              sourcePath: source.file.abs,
              artifactPath: source.file.abs,
            })
            if (!artifact || artifact.sourceSha256 !== digest)
              return failed("source-changed", "Excel source changed while waiting for runtime")
            await input.host.defer({
              id,
              location: caller.location,
              sessionID: caller.sessionID,
              notificationID: SessionMessage.ID.create(),
              request,
              sourceSha256: digest,
              artifact,
              revision,
              state: "waiting-runtime",
            })
            return { status: "pending", checkId: id, artifact, runtime: calculated.runtime }
          }
          if (calculated.code === "source-changed") return failed("source-changed", calculated.detail)
          diagnostics.push("Excel recalculation did not complete: " + calculated.detail)
        }
        if (
          isExcelRecalculateResult(calculated) &&
          calculated.status === "recalculated" &&
          ((await realpath(calculated.path)) !== (await realpath(source.file.abs)) ||
            calculated.sourceSha256 !== digest ||
            typeof calculated.resultSha256 !== "string")
        )
          return failed("source-changed", "Excel source changed before calculation")
        const renderedDigest = calculated?.status === "recalculated" ? calculated.resultSha256 : digest
        if (calculated?.status === "recalculated")
          diagnostics.push(
            JSON.stringify({
              recalculationId: calculated.id,
              errors: calculated.errors,
              diagnostics: calculated.diagnostics,
            }),
          )
        if (artifact) artifact = { ...artifact, sourceSha256: renderedDigest, artifactSha256: renderedDigest }
        // Candidate templates in check order (design §4.2 r6): this session's host-recorded user files, then the bundled
        // template of this kind; the renderer compares each.
        const candidates: TemplateCandidate[] =
          request.kind === "docx" || request.kind === "pptx" ? await userTemplates(input.host, caller, request, source.file, diagnostics) : []
        if (request.kind !== "pdf") {
          const template = readDocumentAssets(input.assets).templates[request.kind]
          candidates.push({ source: "bundled", path: join(input.assets, template.path), sha256: template.sha256 })
        }
        await mkdir(job, { recursive: true })
        const profileRoot = join(input.documentRuntimeRoot, "jobs", renderId)
        if (request.kind !== "pdf")
          prepareDocumentProfile({
            assets: input.assets,
            jobRoot: profileRoot,
            platform: process.platform === "darwin" ? "darwin" : "win32",
            home: homedir(),
          })
        await writeFile(
          join(job, "render.json"),
          JSON.stringify({
            kind: request.kind,
            source: source.file.abs,
            sourceSha256: renderedDigest,
            dpi: request.dpi ?? 144,
            profileRoot,
            templates: candidates.map(({ source, path, sha256 }) => ({ source, path, sha256 })),
            ...(environment.renderState.phase === "ready"
              ? { executable: environment.renderState.executable, version: environment.renderState.version }
              : {}),
          }),
        )
        const execution = input.execute
          ? input.execute(job, environment.python, combined)
          : runDocumentPython(
              {
                operation: "render",
                python: environment.python,
                script: input.renderScript,
                directory: caller.location.directory,
                jobRoot: job,
              },
              combined,
            )
        const output = await execution
        if (combined.aborted) throw Error("document rendering cancelled or timed out")
        if (output.exitCode !== 0) return failed("conversion", `exit ${output.exitCode}: ${output.stderr}`)
        const result: unknown = JSON.parse(output.stdout)
        if (!documentRecord(result)) throw Error("invalid fixed renderer output")
        if (result.status === "failed")
          return failed(
            ["invalid-input", "source-changed", "conversion", "raster", "disk", "structure"].includes(String(result.code))
              ? (result.code as "conversion")
              : "raster",
            String(result.detail),
          )
        if (
          result.status !== "rendered" ||
          result.renderer !== (request.kind === "pdf" ? "pdfium" : "libreoffice-pdfium") ||
          typeof result.rendererVersion !== "string" ||
          !Array.isArray(result.pages) ||
          !result.pages.length ||
          result.pageCount !== result.pages.length
        )
          throw Error("renderer omitted pages or source identity")
        const pages: RenderPage[] = []
        for (const [index, value] of result.pages.entries()) {
          if (
            !documentRecord(value) ||
            value.number !== index + 1 ||
            typeof value.path !== "string" ||
            !Number.isSafeInteger(value.width) ||
            Number(value.width) <= 0 ||
            !Number.isSafeInteger(value.height) ||
            Number(value.height) <= 0
          )
            throw Error("invalid rendered page")
          const path = await realpath(value.path)
          const inside = relative(await realpath(job), path)
          if (isAbsolute(inside) || inside === ".." || inside.startsWith(`..${sep}`))
            throw Error("rendered page escaped its job")
          const png = await readExecutionFile(path)
          const info = documentPngInfo(png)
          if (info.width !== value.width || info.height !== value.height || info.sha256 !== value.sha256)
            throw Error("rendered page identity mismatch")
          pages.push({
            number: index + 1,
            path,
            sha256: String(value.sha256),
            width: Number(value.width),
            height: Number(value.height),
          })
        }
        if (
          createHash("sha256")
            .update(await readExecutionFile(source.file.abs))
            .digest("hex") !== renderedDigest
        )
          return failed("source-changed", "source changed during rendering")
        const receipt = {
          ...artifact!,
          id: renderId,
          revision,
          renderer: request.kind === "pdf" ? ("pdfium" as const) : ("libreoffice-pdfium" as const),
          rendererVersion: result.rendererVersion,
          pages,
          pageCount: pages.length,
          template: templateSource(candidates, result.template),
          diagnostics: [
            ...diagnostics,
            ...(Array.isArray(result.diagnostics)
              ? result.diagnostics.filter((v): v is string => typeof v === "string")
              : []),
            ...(output.stderr ? [output.stderr] : []),
          ],
        }
        await writeDocumentRecord(join(job, "receipt.json"), receipt)
        await writeDocumentRecord(join(archive, "identity.json"), {
          ...identity,
          ...(revision === 0 ? { originalSha256: renderedDigest } : { correctionSha256: renderedDigest }),
        })
        return { status: "rendered", receipt }
      } catch (error) {
        return failed(
          combined.aborted || (error instanceof Error && /timeout/.test(error.message)) ? "timeout" : "raster",
          error instanceof Error ? error.message : String(error),
        )
      }
    }
    try {
      return await Promise.race([
        operation(),
        new Promise<RenderResult>((resolve) => {
          deadline = setTimeout(() => {
            controller.abort()
            resolve({
              status: "failed",
              code: "timeout",
              detail: "document rendering timeout",
              ...(artifact ? { artifact } : {}),
            })
          }, 180_000)
        }),
      ])
    } finally {
      clearTimeout(timer)
      clearTimeout(deadline)
    }
  }
}

const insideOf = (root: string, path: string) => {
  const inside = relative(root, path)
  return !(isAbsolute(inside) || inside === "" || inside === ".." || inside.startsWith(`..${sep}`))
}

/**
 * #1964 design §4.12 —— 高保真预览的转换(插件 RPC `codepuppy.document-preview/convertPdf`)。
 *
 * 预览没有调用方会话,所以不走 `host.environment(caller)`:作业目录建在 `documentRuntimeRoot/jobs/preview-<uuid>`,
 * 与渲染的 LibreOffice profile 根同一个父目录;执行仍是围栏内的 `runDocumentPython` 的 `render` 操作,
 * `render.json.purpose = "preview"` 让 render_document.py 在 PDF 出来后就返回。源文件只读(脚本先核对摘要再复制快照)。
 * 入参来自 main,但这里不当真:python 必须是随包的那一个,soffice 必须落在文档运行时的 LibreOffice 目录里。
 * 失败时自己删掉作业目录;成功时作业目录交给 main 校验、复制进缓存后删除。超时沿用渲染的现值。
 */
export function createDocumentPreviewConverter(input: {
  python: string
  assets: string
  documentRuntimeRoot: string
  renderScript: string
  execute?: typeof runDocumentPython
}) {
  const run = input.execute ?? runDocumentPython
  return async (request: unknown, signal: AbortSignal): Promise<ConvertPdfResult> => {
    const failed = (code: Extract<ConvertPdfResult, { status: "failed" }>["code"], detail: string): ConvertPdfResult => ({
      status: "failed",
      code,
      detail,
    })
    if (!isConvertPdfInput(request)) return failed("invalid-input", "invalid preview conversion parameters")
    if (request.python !== input.python) return failed("invalid-input", "python is not the bundled interpreter")
    let soffice: string
    try {
      soffice = await realpath(request.soffice)
      if (!insideOf(await realpath(join(input.documentRuntimeRoot, "libreoffice")), soffice))
        return failed("invalid-input", "soffice is not the document runtime's LibreOffice")
    } catch {
      return failed("invalid-input", "soffice is not the document runtime's LibreOffice")
    }
    let bytes: Uint8Array
    try {
      bytes = await readExecutionFile(request.sourcePath)
    } catch (error) {
      return failed("invalid-input", error instanceof Error ? error.message : String(error))
    }
    if (createHash("sha256").update(bytes).digest("hex") !== request.sourceSha256)
      return failed("source-changed", "source changed before conversion")
    try {
      if ((await documentContainerKind(bytes)) !== "pptx") return failed("invalid-input", "preview conversion only accepts PPTX")
    } catch (error) {
      return failed("invalid-input", error instanceof Error ? error.message : String(error))
    }
    const combined = AbortSignal.any([signal, AbortSignal.timeout(178_000)])
    const jobs = join(input.documentRuntimeRoot, "jobs")
    const jobRoot = join(jobs, `${DOCUMENT_PREVIEW_JOB_PREFIX}${randomUUID()}`)
    let keep = false
    try {
      await mkdir(jobRoot, { recursive: true })
      prepareDocumentProfile({
        assets: input.assets,
        jobRoot,
        platform: process.platform === "darwin" ? "darwin" : "win32",
        home: homedir(),
      })
      await writeFile(
        join(jobRoot, "render.json"),
        JSON.stringify({
          kind: "pptx",
          purpose: "preview",
          source: request.sourcePath,
          sourceSha256: request.sourceSha256,
          profileRoot: jobRoot,
          executable: soffice,
        }),
      )
      const output = await run(
        { operation: "render", python: input.python, script: input.renderScript, directory: jobRoot, jobRoot },
        combined,
      )
      if (combined.aborted) return failed("timeout", signal.aborted ? "preview conversion cancelled" : "preview conversion timed out")
      if (output.exitCode !== 0) return failed("conversion", `exit ${output.exitCode}: ${output.stderr}`)
      const result: unknown = JSON.parse(output.stdout)
      if (!documentRecord(result)) return failed("conversion", "invalid fixed renderer output")
      if (result.status === "failed") {
        const code = String(result.code)
        return failed(
          code === "source-changed" || code === "structure" || code === "disk" || code === "invalid-input" ? code : "conversion",
          String(result.detail),
        )
      }
      if (result.status !== "converted" || typeof result.pdfPath !== "string" || typeof result.pdfSha256 !== "string")
        return failed("conversion", "renderer omitted the converted PDF")
      const pdfPath = await realpath(result.pdfPath)
      const job = await realpath(jobRoot)
      if (!insideOf(job, pdfPath)) return failed("conversion", "converted PDF escaped its job")
      // 取消可能落在上面几次 await 之间:main 已不再等这份回执,作业目录交不出去就由这里删。
      if (combined.aborted) return failed("timeout", signal.aborted ? "preview conversion cancelled" : "preview conversion timed out")
      keep = true
      return { status: "converted", jobRoot: job, pdfPath, pdfSha256: result.pdfSha256 }
    } catch (error) {
      if (combined.aborted) return failed("timeout", signal.aborted ? "preview conversion cancelled" : "preview conversion timed out")
      return failed("disk", error instanceof Error ? error.message : String(error))
    } finally {
      if (!keep) await rm(jobRoot, { recursive: true, force: true }).catch(() => {})
    }
  }
}
