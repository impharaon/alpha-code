/** Desktop prepared-shell delegation. The host owns authorization and the execution plan. */
export type PreparedShellExecution = {
  readonly fenced: true
  shellID: string
  sessionID: string
  messageID: string
  callID: string
  command: string
  cwd: string
  shell: string
}

/**
 * What the host authorizes: the prepared Shell, plus the global-install and add-on commands this call's approval covers — the card
 * the user answered, or a saved 「始终允许」 — word for word (#2000 C1). Only those may run outside the fence.
 */
export type PackageManagerAuthorization = PreparedShellExecution & { approvedCommands: readonly (readonly string[])[] }

export type ShellPrivateInput = { fd: number; data: Uint8Array }
export type PackageManagerExecutionLease = {
  executionID: string
  nodes: readonly { nodeID: string }[]
  helperService: string
  executionSource: string
  shellPrivateInput: ShellPrivateInput
}
export type PreparedShellDelegate = {
  executionSource: string
  privateInput: ShellPrivateInput
  bindProcess(input: { pid: number }): Promise<void>
  cancel(reason: "cancelled" | "timeout"): Promise<void>
  finish(): Promise<void>
}
