import { createHash } from "node:crypto"
import { readFile } from "node:fs/promises"
import type { DocumentArtifactRecord } from "../../../util/src/codepuppy-document"
import { lstatSync, realpathSync, type Stats } from "node:fs"
import { isAbsolute, relative, resolve, sep } from "node:path"

function isSafeRelPath(rel: string): boolean {
  if (typeof rel !== "string" || rel.length === 0) return false
  if (rel.includes("\u0000")) return false
  if (rel.includes("\\")) return false
  if (rel.startsWith("/")) return false
  if (/^[A-Za-z]:/.test(rel)) return false
  return rel.split("/").every((segment) => segment.length > 0 && segment !== "." && segment !== "..")
}

/** 拒绝码(fail-closed 的枚举):旧端 renderer 据此选状态与文案,不解析散文。 */
export type FileViewerRefusal =
  /** 路径不是安全的 workspace 相对路径(绝对、穿越、空段、NUL…)。 */
  | "invalid-path"
  | "not-found"
  /** 目录输入(AC4:目录一律拒)。 */
  | "not-a-file"
  /** 叶子是 symlink(AC4:不跟随、不读取、不转交)。 */
  | "symlink"
  /** realpath 解析落在 workspace 之外(含父目录 symlink 逃逸)。 */
  | "escapes-workspace"
  /** 校验与 open 之间文件身份变化(替换竞态,AC4)。 */
  | "identity-changed"
  /** 超出该载体的预算(叠放载体 / 保存副本等整文件动作)。 */
  | "too-large"
  /** 并发会话上限。 */
  | "busy"
  | "read-failed"

export type ResolvedWorkspaceFile = {
  abs: string
  size: number
  dev: number
  ino: number
}

export type ResolveResult = { ok: true; file: ResolvedWorkspaceFile } | { ok: false; code: FileViewerRefusal }

/**
 * 把 (workspaceDir, relPath) 解析为一个已证明的普通文件:
 * 相对性 → join → lstat(拒 symlink 叶子、拒目录)→ realpath 全路径圈禁(拒父级 symlink 逃逸)。
 * 绝不返回散文原因 —— 拒绝码是枚举,绝对路径不出本模块。
 */
export function resolveWorkspaceFile(workspaceDir: string, relPath: string): ResolveResult {
  if (typeof workspaceDir !== "string" || workspaceDir.length === 0 || !isAbsolute(workspaceDir))
    return { ok: false, code: "invalid-path" }
  if (!isSafeRelPath(relPath)) return { ok: false, code: "invalid-path" }
  const abs = resolve(workspaceDir, ...relPath.split("/"))
  // join 后仍必须在 workspaceDir 词法范围内(防御性;safe rel 已保证,再钉一道)。
  if (abs !== workspaceDir && !abs.startsWith(workspaceDir + sep)) return { ok: false, code: "invalid-path" }

  let st: Stats
  try {
    st = lstatSync(abs)
  } catch {
    return { ok: false, code: "not-found" }
  }
  if (st.isSymbolicLink()) return { ok: false, code: "symlink" }
  if (st.isDirectory()) return { ok: false, code: "not-a-file" }
  if (!st.isFile()) return { ok: false, code: "not-a-file" }

  let realRoot: string
  let real: string
  try {
    realRoot = realpathSync(workspaceDir)
    real = realpathSync(abs)
  } catch {
    return { ok: false, code: "not-found" }
  }
  // 叶子已证非 symlink;这一步拒的是**父目录**经 symlink 指出 workspace 之外。
  if (real !== realRoot && !real.startsWith(realRoot + sep)) return { ok: false, code: "escapes-workspace" }

  return { ok: true, file: { abs, size: st.size, dev: st.dev, ino: st.ino } }
}

/** Rechecks actual files for failure/pending metadata; a requested output path alone never becomes an artifact. */
export async function resolveDocumentArtifact(
  workspace: string,
  value: Pick<DocumentArtifactRecord, "checkId" | "kind" | "sourcePath" | "artifactPath">,
) {
  const source = resolveWorkspaceFile(workspace, relative(workspace, value.sourcePath).split(sep).join("/"))
  const artifact = resolveWorkspaceFile(workspace, relative(workspace, value.artifactPath).split(sep).join("/"))
  if (!source.ok || !artifact.ok) return
  const sourceBytes = await readFile(source.file.abs)
  const artifactBytes = source.file.abs === artifact.file.abs ? sourceBytes : await readFile(artifact.file.abs)
  return {
    ...value,
    sourcePath: source.file.abs,
    artifactPath: artifact.file.abs,
    sourceSha256: createHash("sha256").update(sourceBytes).digest("hex"),
    artifactSha256: createHash("sha256").update(artifactBytes).digest("hex"),
  }
}

export { documentContainerKind } from "./ooxml"

export function documentPngInfo(bytes: Uint8Array) {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength)
  if (
    bytes.length < 33 ||
    Buffer.from(bytes.subarray(0, 8)).toString("hex") !== "89504e470d0a1a0a" ||
    Buffer.from(bytes.subarray(12, 16)).toString() !== "IHDR"
  )
    throw Error("renderer did not produce a PNG image")
  const width = view.getUint32(16)
  const height = view.getUint32(20)
  if (!width || !height) throw Error("renderer produced an empty PNG")
  return { width, height, sha256: createHash("sha256").update(bytes).digest("hex") }
}
