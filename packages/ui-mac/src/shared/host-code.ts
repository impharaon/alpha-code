import type { PackageId, Sha256 } from "@codepuppy/kernel"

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
  packageId: PackageId
  scopeKey: string
  entryId: string
  directory: string
  digest: { kind: "pinned"; runtimeDigest: Sha256 } | { kind: "observed"; entryDigest: Sha256 }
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
