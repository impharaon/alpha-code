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

/** Which folders the commands of an allowed shell call install into, update or remove from. The native host answers it. */
export type PackageFoldersQuestion = {
  sessionID: string
  messageID: string
  callID: string
  /** Each single command, as the engine's request names it. */
  commands: readonly string[]
  cwd: string
  /** The user set 运行命令 to 启用 themselves: their word also for the folder their own settings install into (U-56). */
  switchedOn?: true
  /** The user allowed the installs among the commands for good, and that rule stands. */
  allowedForGood?: true
  /** The calls of this session whose card allowed the same, and that did not get it done. */
  again?: readonly { messageID: string; callID: string }[]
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
export type PackageManagerHelperLease = LeasedNodes & {
  helper: string
  /** The host waits for the end of this command, also without a node, and says then what came of its installs. */
  awaited?: true
  /** The Seatbelt profile of this one command, when it is not the engine's: with the folder open that its install card named. */
  fence?: string
}
/** What the host found where an install of the command puts its programs, once the command had ended. */
export type PackageInstallOutcome = {
  manager: string
  /** The folder of the programs, and whether the user's account may write there. */
  folder: string
  isTheirs: boolean
  /** The programs a shell finds there by name, those it does not find at all, and those it finds another one for. */
  found: readonly string[]
  hidden: readonly string[]
  shadowed: readonly { name: string; by: string }[]
  /** Nothing came of it because it stayed in the fence: only the host could have run it, and the way the command is written does not let it. */
  fenced?: true
}
export type PreparedShellDelegate = {
  /** What runs in place of the command, with what it alone reads. Absent when the command runs as it is written. */
  executionSource?: string
  privateInput?: ShellPrivateInput
  /** What it runs under in place of the engine's fence. */
  fence?: string
  bindProcess(input: { pid: number }): Promise<void>
  cancel(reason: "cancelled" | "timeout"): Promise<void>
  finish(): Promise<void>
}
