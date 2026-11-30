// ext-mcp-policy — REQ-133 + REQ-135:MCP 写盘的 main 侧 Office 策略闸口(单一入口)。
//
// Code Puppy bundled Office server 的资源与 workspace 路径只能由 main canonicalize;legacy IPC
// (ext-persist-mcp)与 main-only planner 都走这里。REQ-135 另在同一咽喉拒绝已退役的社区
// Excel 身份/包命令,但不保留其 workspace、环境变量或兼容安装策略。

import * as fs from "node:fs"
import * as path from "node:path"
import type { InstallMeta } from "../preload/types"
import type { ConfigResult } from "./ext-config"
import { persistMcp } from "./ext-config"
import { aggregateFilesDigest, sha256Hex } from "./ext-manifest-v2"
import {
  CODEPUPPY_OFFICE_CONNECTORS,
  CODEPUPPY_OFFICE_PYTHON_SLOT,
  CODEPUPPY_OFFICE_SERVER_SLOT,
  WORKSPACE_MARKER,
  codepuppyOfficeInstallCommand,
  checkCodePuppyOfficeMcpSafety,
  isCodePuppyOfficeMcp,
  isRetiredOfficeMcp,
  officeRuntimePython,
  type OfficeRuntimeReadiness,
} from "../shared/office-advisories"
import { resourcesRoot } from "./ext-fs-installer"

/** REQ-105 (#319): the Code Puppy Office connectors execute app-bundled bytes, so the only fact that
 *  identifies WHAT RUNS is the content address of that file — the catalog card version (`1.0.0`)
 *  names the connector, not its bytes. This is the resources-relative payload path recorded with
 *  the digest, so the receipt value is machine-comparable and reproducible across machines. */
export const BUNDLED_OFFICE_SERVER_PATH = "office-mcp/server.py"

/** Content address of the bundled Office stdio server, in the same value domain as every other
 *  receipt `payloadDigest` (aggregateFilesDigest). Trust semantics are the documented builtin ones:
 *  a self-computed consistency identifier, NOT an upstream audit verdict — the authenticity proof
 *  is the app signature. Throws on an unreadable file; the caller turns that into a fail-closed
 *  refusal (an install that silently records no digest is indistinguishable from an audited one). */
export function bundledOfficeServerDigest(serverPath: string): string {
  return aggregateFilesDigest([{ path: BUNDLED_OFFICE_SERVER_PATH, sha256: sha256Hex(fs.readFileSync(serverPath)) }])
}

/** REQ-105 (#319): the write-policy verdict now also carries the executed artifact's content
 *  address for Code Puppy Office connectors, so the install transaction can persist it into the receipt
 *  without the planner re-deriving or guessing it. Absent for every other MCP — an absent digest
 *  means "not recorded", never "audited". */
export type McpWritePolicyResult = { ok: true; artifactDigest?: string } | { ok: false; reason: string }

/** The bundled interpreter under Code Puppy's resources on `platform` (I-04: Windows has `python.exe`, not `bin/python3`). */
export function officeRuntimePythonPath(codepuppyResources: string, platform: string): string {
  return path.join(codepuppyResources, "office-runtime", ...officeRuntimePython(platform).split("/"))
}

/** #1564 AC1: the four first-party Office entries always persist main's template — the app-bundled
 *  interpreter and server resolved against Code Puppy's resources, the `{workspace}` spawn-time marker —
 *  whatever command the catalog card (or a legacy uv-era card) carried. Card tokens are not compared or
 *  consumed. Boot reconciliation owns migrating already-installed entries. */
function applyCodePuppyOfficeWorkspacePolicy(name: string, server: Record<string, unknown>, platform: string): McpWritePolicyResult {
  if (!isCodePuppyOfficeMcp(name, server)) return { ok: true }
  const command = Array.isArray(server.command) && server.command.every((argument) => typeof argument === "string")
    ? (server.command as string[])
    : []
  const connector = CODEPUPPY_OFFICE_CONNECTORS.find((candidate) =>
    candidate.name === name || command.includes(candidate.format),
  )
  if (!connector) return { ok: false, reason: "unknown Code Puppy Office connector mode (REQ-133 fail-closed)" }
  try {
    const codepuppyResources = fs.realpathSync(resourcesRoot())
    const serverPath = fs.realpathSync(path.join(codepuppyResources, "office-mcp", "server.py"))
    if (path.relative(codepuppyResources, serverPath).startsWith(`..${path.sep}`)) {
      return { ok: false, reason: `${connector.name} bundled server escaped Code Puppy resources (REQ-133)` }
    }
    server.command = codepuppyOfficeInstallCommand(connector.format).map((argument) =>
      argument === CODEPUPPY_OFFICE_SERVER_SLOT
        ? serverPath
        : argument === CODEPUPPY_OFFICE_PYTHON_SLOT
          ? officeRuntimePythonPath(codepuppyResources, platform)
          : argument,
    )
    const safety = checkCodePuppyOfficeMcpSafety(name, server, WORKSPACE_MARKER, codepuppyResources, undefined, platform)
    if (!safety.ok) return safety
    // REQ-105 (#319) fail-closed: a Code Puppy Office install never persists without the content
    // address of the bytes it will execute. readFileSync failing here lands in the same catch as a
    // missing bundled server — refuse rather than write a receipt that cannot name what runs.
    return { ok: true, artifactDigest: bundledOfficeServerDigest(serverPath) }
  } catch {
    return { ok: false, reason: `${connector.name} bundled server is unavailable (REQ-133 fail-closed)` }
  }
}

/** #1564 AC3: the bundled Office runtime is ready when its interpreter is executable and the shared server
 *  resolves inside Code Puppy's resources — the same two paths the write policy puts into the command.
 *  (Node treats X_OK as F_OK on Windows, which has no execute bit.) */
export function officeRuntimeReadiness(codepuppyResourcesRoot: string = resourcesRoot(), platform: string = process.platform): OfficeRuntimeReadiness {
  try {
    const codepuppyResources = fs.realpathSync(codepuppyResourcesRoot)
    const serverPath = fs.realpathSync(path.join(codepuppyResources, "office-mcp", "server.py"))
    if (path.relative(codepuppyResources, serverPath).startsWith(`..${path.sep}`)) return { ok: false, reason: "office-runtime-missing" }
    fs.accessSync(officeRuntimePythonPath(codepuppyResources, platform), fs.constants.X_OK)
    return { ok: true }
  } catch {
    return { ok: false, reason: "office-runtime-missing" }
  }
}

/** #378(Codex 裁决 Q2):策略闸口的持久化剥离面 —— 单装事务先应用策略再把最终 durable 交
 *  config action(引擎落盘),不得经 persistMcp 直写。 */
export function applyMcpWritePolicy(name: string, server: Record<string, unknown>, platform: string = process.platform): McpWritePolicyResult {
  if (server && typeof server === "object") {
    if (isRetiredOfficeMcp(name, server)) {
      return { ok: false, reason: "community excel-mcp-server is retired; use mcp:codepuppy-excel (REQ-135)" }
    }
    return applyCodePuppyOfficeWorkspacePolicy(name, server, platform)
  }
  return { ok: false, reason: "invalid server config" }
}

/** MCP 写盘唯一策略入口(未策展直写通道):先过 Office 策略(拒绝即 fail-closed 不落盘),
 *  再 persistMcp。单装 catalog 事务走 applyMcpWritePolicy + config action。 */
export function persistMcpWithPolicy(name: string, server: Record<string, unknown>, meta?: InstallMeta): ConfigResult {
  if (server && typeof server === "object") {
    const policy = applyMcpWritePolicy(name, server)
    if (!policy.ok) return policy
  }
  return persistMcp(name, server, meta)
}
