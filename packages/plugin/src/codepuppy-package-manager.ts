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
export type PackageManagerAuthorization = PreparedShellExecution & {
  approvedCommands: readonly (readonly string[])[]
  /**
   * What of the command this call may run outside the fence, as the engine's own scanner reads it (ext engine/package-manager-plan.ts).
   * The native host runs of it what the command itself says and the user approved. The Electron host plans the command itself.
   */
  plan?: readonly PackageManagerPlannedNode[]
}

export type PackageManagerPlannedNode = {
  nodeID: string
  kind: "homebrew" | "addon" | "install"
  program: string
  argv: readonly string[]
  cwd: string
  /** What the command itself sets for the program, and which names it takes away. */
  assignments: readonly { name: string; value: string }[]
  unset: readonly string[]
}

export type ShellPrivateInput = { fd: number; data: Uint8Array }
type LeasedNodes = {
  executionID: string
  nodes: readonly { nodeID: string }[]
  helperService: string
  shellPrivateInput: ShellPrivateInput
}
export type PackageManagerExecutionLease = LeasedNodes & { executionSource: string }
/** The lease of a host that goes by the engine's plan: the engine writes the command around the nodes that host took on. */
export type PackageManagerHelperLease = LeasedNodes & { helper: string }
export type PreparedShellDelegate = {
  executionSource: string
  privateInput: ShellPrivateInput
  bindProcess(input: { pid: number }): Promise<void>
  cancel(reason: "cancelled" | "timeout"): Promise<void>
  finish(): Promise<void>
}
