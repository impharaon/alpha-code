// north-star:codepuppy-owned — runtime admission and checkpoint data; no host or ledger imports.
type HostCodeDigest = `sha256:${string}`
export type OpenCodePluginBinding =
  | {
      materialization: "copy"
      sourceKey: string
      policyResources: readonly string[]
      runtimeDigest: HostCodeDigest
      runtimeRoot: string
      loadTarget: string
    }
  | { materialization: "link"; sourceKey: string; policyResources: readonly string[] }

export type EnginePurpose = "interactive" | "automation"
export type HostCodeError =
  | "unknown-preview"
  | "source-changed"
  | "project-changed"
  | "revision-changed"
  | "consent-required"
  | "managed-install-required"
  | "policy-denied"
  | "project-untrusted"
  | "integrity-mismatch"
  | "abi-incompatible"
  | "path-escape"
  | "reserved-id"
  | "quarantined"
  | "runtime-unavailable"
  | "transaction-failed"
export type HostCodeResult<T> = { ok: true; value: T } | { ok: false; code: HostCodeError }
export type HostCodeRef =
  | { kind: "candidate"; candidateId: string }
  | { kind: "catalog"; catalogId: string }
  | { kind: "installed"; packageId: string; scopeKey: string }
  | { kind: "native"; directory: string; file: string; entry: string }
export type HostCodePreviewRequest = {
  action: "install" | "enable" | "update"
  ref: HostCodeRef
  scope: { kind: "global" } | { kind: "project"; directory: string }
}
export type HostCodePreview = {
  previewId: string
  name: string
  sourceLabel: string
  revisionLabel: string
  disclosure: "host-code-unsandboxed-v1"
  consentRequired: boolean
}
export type HostCodeOutcome =
  | { phase: "setup-complete" }
  | { phase: "load-failed"; reason: "load-failed" | "reserved-id"; detail?: string }
export type HostCodeBeginRequest = {
  type: "host-code.begin"
  requestId: string
  packageId: string
  scopeKey: string
  entryId: string
  directory: string
  digest: { kind: "pinned"; runtimeDigest: HostCodeDigest } | { kind: "observed"; entryDigest: HostCodeDigest }
}
export type HostCodeBeginReply = {
  type: "host-code.begin.reply"
  requestId: string
  result: { ok: true; attemptId: string } | { ok: false; code: HostCodeError }
}
export type HostCodeSettle = { type: "host-code.settle"; requestId: string; attemptId: string } & HostCodeOutcome
export type HostCodeRecoveryRequest = { packageId: string; scopeKey: string; action: "retry" | "disable" | "uninstall" }
export const HOST_CODE_DISCLOSURE =
  "此插件会在你的电脑上运行代码，不受沙盒保护，拥有与你相同的本机权限，可以读取和修改文件、访问网络。只安装你信任的插件。后台自动化不会加载此类插件。"

/** Only the snapshot fields consumed by pre-evaluation admission. */
export type RuntimePluginPackage = {
  packageId: string
  scope: "global" | { scopeKey: string; projectPath: string }
  grants: readonly string[]
  entries: readonly {
    entry: { id: string; kind: string }
    enabled: boolean
    tripped: boolean
    hostCode?: OpenCodePluginBinding
  }[]
}

export const HOST_CODE_TIMING = { heartbeat: 5_000, heartbeatLost: 30_000, healthy: 60_000, startupStall: 60_000, resumeGrace: 30_000 } as const

export type RuntimePluginRefusal = { packageId: string; scopeKey: string; entryId: string; directory: string; code: HostCodeError }
export type HostCodeRuntimeView = {
  packageId: string
  scopeKey: string
  projectPath?: string
  name: string
  sourceLabel: string
  revisionLabel: string
  state: "normal" | "disabled" | "quarantined" | "pending"
  reason?: HostCodeError | "disabled"
  tripReason?: "load-failed" | "reserved-id" | "engine-exit" | "startup-stall" | "heartbeat-lost" | "incomplete-start"
  quarantinedAt?: string
}
