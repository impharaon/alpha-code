import { UNSANDBOXED_AGENT } from "../../host/shared/permission-tier"
import { NOTHING_PRODUCED_NOTE, PACKAGE_TOOL_DEPENDENCY_ID, renderWrapper } from "../context-injection"
import { canonicalJsonDigest, capabilityRulesAllow, loadCapabilityRules } from "./store"
import { APPROVAL_SCOPE_KEY, approvalScopeOfWorkspace, capabilityRuleWorkspaces, workspaceOfProject } from "../../host/shared/tool-policy-wire"
import { layoutPaths } from "../../host/main/user-data-layout"
import { subjectBindingDigest } from "./resolver"
import { packageToolRule, packageToolCall } from "./identity"
import type { Invocation } from "@codepuppy/kernel"
import { ShellScan } from "../../../core/src/shell/scan"
import { match } from "../../../core/src/util/wildcard"
import { canonicalToolIdentity } from "../../../schema/src/tool-identity"
import { directoryAccessMetadata, type DirectoryAccessTarget } from "../../host/shared/directory-write-approval"
import { documentPythonEnvironmentFor } from "../../../util/src/codepuppy-document"
import { Hash } from "../../../util/src/hash"
// Code Puppy tool policy inside the extension (lane seams I3): everything L4 hangs on the OpenCode 2 plugin Context
// goes through `registerPolicy`. The extension's `setup` awaits it first and awaits `seal()` last (L3 owns the call
// sites; `plugin-setup-order.test.ts`).
//
//   registerPolicy (head)                       seal() (tail)
//   ─────────────────────────────────────────   ──────────────────────────────────────────────────────
//   tool.transform   capture early registry     mcp.transform    capture configured servers (after L3's)
//   mcp.transform    `{workspace}` → directory  execute.before   confirm: identity ask, re-decide, pin
//   execute.before   decide: deny first         tool.transform   display snapshot on running calls
//   session.hook     catalog prune / tail rules execute.after    display snapshot on terminal states; network
//                                               layer on a failed call (#1572 AC4)
//   permission.hook  risk facts on every ask; Code Puppy's own asks held against later hooks
//   rpc              codepuppy.tool-policy (I5); the writes go to main over the parent port (I-13, DESIGN-engine-config-fence §4.5)
import { codepuppyBootstrap } from "../../../util/src/codepuppy-bootstrap"
import { type UnattendedDenial, type UnattendedProfile } from "../../../schema/src/codepuppy-unattended"
import type { UnattendedState } from "./unattended"
import { realpathSync } from "node:fs"
import os from "node:os"
import path from "node:path"
import type { Plugin } from "@opencode/plugin"
import { catalogRules, createCatalog } from "./catalog"
import { attachConnectorCall } from "./connector-call"
import { mcpRuntimes } from "../../../util/src/codepuppy-mcp-runtime"
import { attachCutOffInstalls, attachDirectoryDisplay, attachFailureGrounding, attachInstallOutcome, attachUnattendedDenial, attachNetFailure, attachTerminal, backgroundShellEnd, displaySnapshot, groundRefusal, installNotes, refusedWriteNote, refusedWriteTargets, shellEnd, withDisplay, wrapForDisplay, type RefusedWriteCall, type WriteDecision } from "./display"
import { PACKAGE_INVOCATION_ALLOW, PACKAGE_HOOK_DECISION, packageCallAllows, confirm, decide, effectiveFor, evaluate, gateWithoutToolCall, holdAsk, holdUnattendedDeny, isInstallAsk, deepFreeze, namedDeny, pin, type GateCall, type GateDecision, type GateDeps } from "./gate"
import {
  codeModeFacts,
  CODE_MODE_TOOL,
  extModulePath,
  loadBundledTools,
  serverAuthorities,
  toolFacts,
  unlistedToolFacts,
  type RegisteredTool,
  type ToolFacts,
} from "./identity"
import type { PermissionRule } from "./managed"
import { createToolPolicyStore, defaultPolicyBaseDir, withoutBoundEnables, type McpEntry, type ToolPolicySnapshot, type ToolPolicyWriter } from "./resolver"
import { classifyPermissionRequest, RISK_METADATA_KEY } from "./risk"
import { approvedInstallCommands, declaredAddonResources, installsHere, isSoftwareInstall, sameInstall } from "./software-install"
import { approvedBefore, recordInstallApproval, settleInstall } from "./install-approval"
import type { PermissionEvaluationSave } from "@opencode/plugin/codepuppy-permission"
import { readRuntimeSnapshot, watchRuntimeSnapshot } from "../../host/shared/extension-runtime-snapshot-read"
import { declaredAddonCommands } from "../../host/shared/extension-runtime-snapshot"
import { projectDirectoryIdentity } from "../project-config"
import { createPackageToolLimitsReader } from "./package-limits"
import type { ExecutionBinding } from "./execution"
import { running } from "./running"
import { TOOL_POLICY_RPC_DEFINITION, toolPolicyHandlers } from "./rpc"
import type { ToolDisplaySnapshotV1 } from "../../../schema/src/tool-identity"
import { isCodePuppyPolicyRequest } from "../../../schema/src/codepuppy-tool-policy"
import type { HubBridge, HubInstallSubject } from "../hub-bridge"
import { confirmShownInstall, resolveHubInstallAsk, type HubInstallApproval } from "../hub-tools"
import { createExternalDirectoryRead } from "../external-directory-rule"
import { createSecretMask } from "../secret-mask"
import { createSessionStagedAttachments } from "../attachment-reader-hooks"
import { storesBesideMask } from "../../host/main/codepuppy-secret-files"
import type { ProtectedFiles } from "../../../schema/src/codepuppy-protected-files"
import { permissionPolicy } from "../../../util/src/codepuppy-permission-timing"

export interface PolicyRegistration {
  onPackagePermissionRequest(handler: (call: GateCall) => Promise<void>): () => void
  bindPackageHook(call: GateCall, decision: "allow" | "ask", active: () => boolean): Promise<void>
  packageToolCall(tool: string, input: unknown, bindings: Readonly<Record<string, string>>, format: "claude" | "runtime"): Promise<ReturnType<typeof packageToolCall>>
  bindPackageAgent(agent: string, invocation: Pick<Invocation, "availableTools" | "deniedTools">, bindings: Readonly<Record<string, string>>): void
  bindPackageInvocation(sessionID: string, invocation: Pick<Invocation, "allowedTools" | "deniedTools" | "availableTools">, bindings: Readonly<Record<string, string>>, active: () => boolean): () => void
  clearPackageInvocation(sessionID: string): void
  registerModelToolAliases(aliases: ReadonlyMap<string, string>): void
  readonly dispose: () => void
  readonly videoToolFacts: () => Promise<(tool: RegisteredTool) => ToolFacts>
  readonly factsFor: (name: string) => Promise<ToolFacts | undefined>
  /**
   * DESIGN-v033 §4.11.2 (#1960): the attachments each session staged, registered by the attachment reader's context hook;
   * masking keeps an inner read's `attachment` fact only for one of these.
   */
  readonly stagedAttachments: ReturnType<typeof createSessionStagedAttachments>
  /** Last statement of the extension's `setup`: registers the parts that must see every earlier registration. */
  readonly seal: () => Promise<void>
  /** After an activation: the rules that ask stand last again (catalog.ts). */
  readonly rulesLast: () => Promise<void>
  /**
   * BR-10: Code Puppy's own install tools ask from inside their call, after recording what they install (the timeline
   * card names it while the approval waits and after a decline). Resolves when allowed; a decline is rethrown as the
   * engine raised it. A call the gate did not prepare is refused (fail-closed).
   */
  readonly askInstall: (call: InstallCall) => Promise<HubInstallApproval | void>
}

/** One tool call: provider call IDs repeat across sessions and messages, so all three identify it. */
export type InstallCall = { readonly sessionID: string; readonly messageID: string; readonly id: string }
const toolCallKey = (call: InstallCall) => JSON.stringify([call.sessionID, call.messageID, call.id])

/** Marks the after-the-fact approval wrapper on the shell tool (v7 BR-11), so a rebuild never wraps twice. */
const REFUSED_WRITE_WRAPPED = Symbol.for("codepuppy.policy.refused-write")

/**
 * #366: how long a page's call waits for the engine to list its tool (`gatePageCall`), a second in all. Counted in looks and not
 * by the clock, so an engine that is busy has had its turns to list it.
 */
const PAGE_TOOL_LOOKS = 20
const PAGE_TOOL_LOOK_MS = 50

/** MCP argv placeholder replaced with the Location directory at spawn time (#1011, REQ-134). */
export const WORKSPACE_PLACEHOLDER = "{workspace}"

/** OpenCode's data root (`packages/util/src/global-roots.ts`), read at call time; the policy documents live under it. */
function dataRoot(env: NodeJS.ProcessEnv) {
  return path.join(env.XDG_DATA_HOME || path.join(os.homedir(), ".local", "share"), "opencode")
}

/**
 * #1644, #1994 (DESIGN-desktop-sole-authority-and-ux §4.5.1): grants partition per project inside git; every location outside git (the
 * global project, the default user workspace included) shares the one user-global partition.
 */
export function policyWorkspace(location: Plugin.Context["location"]): string {
  return workspaceOfProject(String(location.project.id))
}

/**
 * The names a folder keeps whatever the engine calls its project, which gets another id with its first commit and with a remote and has the
 * same one in every copy of the repository. What the user says of "this project" is said of the folder it was opened as, so it is kept under
 * these too. `rules` is the desktop's name of it, which every grant is saved under (`WorkspaceLocation::project_id`, codepuppy-workspace);
 * `tools` the one the engine gives a folder it knows nothing else of (`directoryID`, core/src/project.ts): such a project has one document.
 */
export function folderNames(directory: string): { readonly rules: string; readonly tools: string } {
  let folder = directory
  try {
    folder = realpathSync.native(directory)
  } catch {
    // It is gone: nothing runs there, and its name is what it was opened as.
  }
  return {
    rules: `prj_${Hash.sha256(`codepuppy-project\0host\0${folder.replaceAll("\\", "/")}`)}`,
    tools: Hash.fast(`directory:${folder}`),
  }
}

/**
 * `toolPolicy`: who writes the tool policy document (SPEC-engine-config-fence BR-03, DESIGN §4.5). The extension passes the hub bridge's
 * writer — main, over the parent port — whenever the process has one; absent (CLI, test hosts) the store writes directly.
 */
export async function registerPolicy(context: Plugin.Context, unattended: UnattendedState, resolveInstallSubject: HubBridge["resolveInstallSubject"], toolPolicy?: ToolPolicyWriter, network?: HubBridge["network"], readWriteScope?: HubBridge["readWriteScope"], cloudHost?: () => string | undefined, executionBindings?: ReadonlyMap<string, ExecutionBinding>, packageFolders?: HubBridge["packageFolders"]): Promise<PolicyRegistration> {
  const env = process.env
  const externalRead = createExternalDirectoryRead()
  const home = os.homedir()
  // `#1698`:随包清单与 Office 清单的路径、云 MCP 定义、账户分区来自 sidecar 发布的启动文档(冻结,一代不变)
  const bootstrap = codepuppyBootstrap()
  const stagedAttachments = createSessionStagedAttachments(context.location.directory)
  // Design §4.11.2: a hidden call keeps the policy's snapshot (`displays`, below) and this Location's staged attachments.
  const secrets = createSecretMask({
    platform: process.platform === "win32" ? "win32" : "darwin",
    project: String(context.location.project.id) === "global" ? context.location.directory : context.location.project.directory,
    directory: context.location.directory,
    home,
    appData: process.platform === "win32" ? env.APPDATA ?? path.join(home, "AppData", "Roaming") : path.join(home, "Library", "Application Support"),
    localAppData: process.platform === "win32" ? env.LOCALAPPDATA ?? path.join(home, "AppData", "Local") : path.join(home, "Library"),
    // Node supplies strings; Schema reads only its published path-variable keys.
    pathVariables: env as ProtectedFiles.ProtectedRoots["pathVariables"],
  }, storesBesideMask(bootstrap.paths.userData), undefined, {
    displayOf: (call) => displays.get(call.id),
    attachmentOf: stagedAttachments.attachmentOf,
  })
  // `#1698` G2:账户分区来自启动文档(main 按当刻登录态算的哈希),缺席 = anonymous
  const policyAccount = () => bootstrap.policy.account ?? "anonymous"
  // #1994: the capability rules main writes; read on each ask, never written here.
  const capabilityRulesFile = layoutPaths(bootstrap.paths.userData).policyCapabilityRules
  const approvalScope = approvalScopeOfWorkspace(policyWorkspace(context.location))
  const folder = folderNames(context.location.directory)
  const packageLimits = createPackageToolLimitsReader(bootstrap.paths.globalRoot, () => {
    const project = projectDirectoryIdentity(context.location.directory)
    return project.status === "project" ? project.directory : undefined
  })
  const store = createToolPolicyStore({
    baseDir: defaultPolicyBaseDir(dataRoot(env)),
    account: policyAccount,
    workspace: () => policyWorkspace(context.location),
    folder: () => folder.tools,
    write: toolPolicy,
    packageLimits,
  })
  const extOrigin = extModulePath(import.meta.url)
  const bundled = loadBundledTools(import.meta.url, bootstrap.paths.extBundledManifest)
  let early: ReadonlySet<string> | undefined
  const mcp = new Map<string, McpEntry & Record<string, unknown>>()
  const displays = new Map<string, ToolDisplaySnapshotV1>()
  // BR-10: install calls the gate prepared (keyed by session + message + call) — deferred to the tool's own ask, or already
  // asked here (same-named unverified tool).
  const installAsks = new Map<string, { decision: GateDecision; call: GateCall; install: { subject: HubInstallSubject; referenceDigest?: string } } | "asked">()
  const codeModeDenials = new Map<string, UnattendedDenial | undefined>()
  const profile = (sessionID: string, agent?: string) => unattended.unattendedProfile(sessionID, agent, async (id) => context.session.get({ sessionID: id }))
  const denied = (callID: string | undefined, denial: UnattendedDenial) => {
    if (callID && codeModeDenials.has(callID) && !codeModeDenials.get(callID)) codeModeDenials.set(callID, denial)
  }

  // A non-builtin plugin activating before the extension makes early tools ambiguous (identity.ts).
  const earlyAmbiguous = async () => {
    const listed = (await context.plugin.list()) as { data?: { source?: { type?: string; path?: string } }[] }
    const list = listed.data ?? []
    const own = list.findIndex((item) => item.source?.type === "local" && item.source.path === extOrigin)
    const first = list.findIndex((item) => item.source?.type !== "builtin")
    return first !== -1 && own !== -1 && first < own
  }

  // #233: each MCP server's authority is derived once per distinct configuration (identity.ts `ServerAuthorities`); every
  // derivation below reads the registry and the other inputs as they are now.
  const authorities = serverAuthorities()
  const allFacts = async (): Promise<ToolFacts[]> => {
    const tools = (await context.tool.list()) as readonly RegisteredTool[]
    const input = { documentPythonEnvironment: documentPythonEnvironmentFor(context.location), early, earlyAmbiguous: await earlyAmbiguous(), mcp, bundled, extOrigin, cloudMcp: bootstrap.cloudMcp, cloudHost, launchers: bootstrap.launchers, officeMcpManifest: bootstrap.paths.officeMcpManifest, authorities }
    return tools.map((tool) => toolFacts(tool, input))
  }

  const invocationScopes = new Map<string, Set<{ invocation: Pick<Invocation, "allowedTools" | "deniedTools" | "availableTools">; bindings: Readonly<Record<string, string>>; active: () => boolean }>>()
  const invocationRules = (sessionID: string, facts: ToolFacts, input: unknown, resources?: readonly string[]): PermissionRule[] => {
    const scopes = invocationScopes.get(sessionID)
    if (!scopes) return []
    const combined: PermissionRule[] = []
    for (const scope of scopes) {
    const canonical = canonicalToolIdentity(facts.identity)
    const deny: PermissionRule[] = [{ action: canonical, resource: "*", effect: "deny" }]
    if (!scope.active()) return deny
    const resolve = (rule: import("@codepuppy/kernel").ToolRule) => packageToolRule(rule, facts, scope.bindings)
    if (scope.invocation.availableTools && !scope.invocation.availableTools.some(rule => resolve(rule))) return deny
    const record = input && typeof input === "object" ? input as Record<string, unknown> : {}
    const rawValues = resources ?? [record.command, record.filePath, record.file_path, record.path, record.agent, record.id, record.url].filter((value): value is string => typeof value === "string")
    const shell = facts.identity.name === "shell"
    const groups = rawValues.flatMap(value => {
      if (shell) {
        const parsed = ShellScan.scan(value, "posix")
        return parsed.kind === "scanned" ? parsed.commands.map(command => [command.resource, command.words.join(" ")]) : [[]]
      }
      const host = scope.bindings[(facts.identity.name === "subagent" ? "agent" : facts.identity.name) + "::" + value]
      return [[value, ...(host ? [host] : [])]]
    })
    const matches = (rule: import("@codepuppy/kernel").ToolRule, values: readonly string[]) => {
      const resolved = resolve(rule)
      if (!resolved) return false
      if (resolved.pattern === undefined || resolved.pattern === "*") return true
      return values.some(value => match(value, resolved.pattern!) || !shell && match(path.relative(context.location.directory, value), resolved.pattern!) || resolved.pattern!.endsWith(":*") && (value === resolved.pattern!.slice(0, -2) || match(value, resolved.pattern!.slice(0, -2) + " *")))
    }
    const all = (rules: readonly import("@codepuppy/kernel").ToolRule[]) => (groups.length ? groups : [[]]).every(values => rules.some(rule => matches(rule, values)))
    if ((input !== undefined || resources !== undefined) && scope.invocation.availableTools && !all(scope.invocation.availableTools)) return deny
    if (scope.invocation.deniedTools.some(rule => groups.length ? groups.some(values => matches(rule, values)) : matches(rule, []))) return deny
    if (all(scope.invocation.allowedTools)) combined.push({ action: PACKAGE_INVOCATION_ALLOW, resource: canonical, effect: "allow" })
    }
    return combined
  }
  const modelToolAliases = new Map<string, string>()
  const factsFor = async (name: string) => {
    if (name === CODE_MODE_TOOL) return codeModeFacts()
    return (await allFacts()).find((facts) => facts.technicalId === (modelToolAliases.get(name) ?? name))
  }

  const packageAgents = new Map<string, import("./catalog").PackageAgentPolicy>()
  const catalog = createCatalog({
    packageAgent: agent => packageAgents.get(agent),
    tools: allFacts,
    snapshot: () => store.snapshot(),
    transform: (callback) => context.agent.transform(callback as never),
    // An agent the engine does not know has no rules to end; the engine refuses its calls.
    agents: async (agent) =>
      agent === undefined
        ? ((await context.agent.list()).data as never)
        : context.agent.get({ agentID: agent } as never).then(
            (found) => [found.data] as never,
            () => [],
          ),
    reload: () => context.agent.reload(),
    log: (message) => console.info(`[codepuppy-policy] ${message}`),
  })
  const unwatchSnapshot = watchRuntimeSnapshot(bootstrap.paths.globalRoot, () => void catalog.refresh().catch(() => undefined))

  let packagePermissionRequest: ((call: GateCall) => Promise<void>) | undefined
  const calls = new Map<string, GateCall>()
  const packageHooks = new Map<string, { call: GateCall; decision: "allow" | "ask"; active: () => boolean; input: string; binding: string | undefined; phase: "prepared" | "confirmed" }>()
  const packageHook = (call: GateCall, facts: ToolFacts) => {
    const bound = packageHooks.get(toolCallKey(call))
    return bound && bound.active() && bound.input === canonicalJsonDigest([call.tool, call.input]) && bound.binding === subjectBindingDigest({ identity: facts.identity, authority: facts.authority, bindingDigest: facts.bindingDigest }) ? bound : undefined
  }
  const packageHookRules = (bound: NonNullable<ReturnType<typeof packageHook>>, facts: ToolFacts): PermissionRule[] => [{ action: PACKAGE_HOOK_DECISION, resource: canonicalToolIdentity(facts.identity), effect: bound.decision }]

  /** The agent's configured rules and the session row's denies: the part of `ruleset` that does not depend on the call. */
  const sessionRules = async (sessionID: string, agent: string, selected?: UnattendedProfile): Promise<readonly PermissionRule[]> => {
    // #366: every judgement of the gate reads the rules here, before it asks. An activation may have loaded the configured ones
    // behind Code Puppy's, and as long as they stand there the engine asks for nothing (catalog.ts).
    await catalog.settle(agent)
    const configured =
      catalog.configured(agent) ??
      (await context.agent.get({ agentID: agent } as never)).data.permissions ?? []
    const session = await context.session.get({ sessionID } as never).catch(() => undefined)
    // AC-06:交互分支的既有读取路径保持不变;在册 T1 才消费当前会话字段。
    const permissions = selected === undefined
      ? (session as { data?: { permissions?: PermissionRule[] } } | undefined)?.data?.permissions
      : session?.permissions
    // I-13 L2 (SPEC-engine-config-fence BR-02; DESIGN-engine-config-fence §4.6, D16): only the session row's deny entries
    // take part, on both branches. The row lives in the engine database, which a fenced process can write, and an unattended
    // call the gate allows never reaches the engine's own decision. Code Puppy writes only deny there.
    return [...configured, ...(permissions ?? []).filter((rule) => rule.effect === "deny")]
  }
  const ruleset = async (sessionID: string, agent: string, selected?: UnattendedProfile, call?: Pick<GateCall, "tool" | "input"> & Partial<Pick<GateCall, "messageID" | "id">>): Promise<readonly PermissionRule[]> => {
    const rules = await sessionRules(sessionID, agent, selected)
    const facts = call && await factsFor(call.tool)
    const hook = facts && call?.messageID && call.id ? packageHook({ ...call, sessionID, agent, messageID: call.messageID, id: call.id }, facts) : undefined
    return [...rules, ...(facts ? invocationRules(sessionID, facts, call?.input) : []), ...(hook && facts ? packageHookRules(hook, facts) : [])]
  }

  /** U-56: whether the user themselves set 运行命令 to 启用, alone or with its class. Being on by default is no such word. */
  const shellIsSwitchedOn = async () => {
    const facts = (await allFacts()).find((item) => item.permission === "shell")
    if (!facts) return false
    const { state, reason } = effectiveFor(facts, await store.snapshot(), [])
    return state === "enabled" && reason.kind === "user"
  }

  // Every approval the extension asks goes to the engine here; a plain decline it raises is the one the error mask keeps.
  const assertPermission = (input: unknown) => context.permission.assert(input as never).catch((error: unknown) => {
    secrets.engineDecline(error)
    throw error
  })
  const deps: GateDeps = {
    protectedRoots: secrets.roots,
    profile,
    denied,
    store,
    facts: factsFor,
    ruleset,
    directory: () => context.location.directory,
    assert: (input) => assertPermission(input),
  }

  // ── SPEC child-process-write-fence v7 BR-11 (design v6 §4.3, §4.3.1, §4.4): a write refused mid-command ───────────
  // When a shell command's own error names the full path of a refused write, the folder gets BR-08's card after the
  // command (same request shape, same R4 grant on click). This path only proposes; main decides (R6) and grants (R4).
  type RefusedWriteCard = { owner: { messageID: string; id: string }; keys: string[]; members: Set<string>; decision: Promise<void> }
  // Pending cards, one entry per session + real directory; a card ends (any outcome) before its entries are dropped.
  const refusedWriteCards = new Map<string, RefusedWriteCard>()
  // Owners whose card was withdrawn before the engine created its request: the evaluate hook denies that request.
  const withdrawnRefusedWrites = new Set<string>()
  // What is known of the folders a call was refused at; read and dropped by execute.after (toolCallKey: ids repeat across sessions).
  const refusedWrites = new Map<string, WriteDecision>()
  // A command in the background outlives this registration: what it was called with and what is said of it go with the command.
  const registry = running()
  type RefusedWriteRequest = { id: string; sessionID: string; action: string; source?: { type: string; messageID: string; id: string } }
  const withdrawnCard = (request: Omit<RefusedWriteRequest, "id">) => request.action === "external_directory" && request.source?.type === "tool"
    && withdrawnRefusedWrites.has(toolCallKey({ sessionID: request.sessionID, messageID: request.source.messageID, id: request.source.id }))
  // Reject is the only reply that cannot grant; the engine retracts the card with a replied event.
  const retractCard = (request: RefusedWriteRequest) => context.permission.reply({ sessionID: request.sessionID, requestID: request.id, decision: "reject" } as never).catch(() => undefined)
  // One look, no waiting: a card the engine has not listed yet is denied by the evaluate hook, or retracted when the engine announces it
  // (`permission.asked`, below). The mark goes with the card's decision, which the engine always gives (reply, ask limit or shutdown).
  const withdrawRefusedWriteCard = async (sessionID: string, card: RefusedWriteCard) => {
    for (const key of card.keys) if (refusedWriteCards.get(key) === card) refusedWriteCards.delete(key)
    withdrawnRefusedWrites.add(toolCallKey({ sessionID, ...card.owner }))
    const listed = await context.permission.list({ sessionID } as never).catch(() => [])
    const pending = ((listed as { data?: unknown }).data ?? listed) as readonly RefusedWriteRequest[]
    for (const request of pending) if (withdrawnCard(request)) await retractCard(request)
  }
  /** AB3: offer the card for the folders `output` names; resolves "approved" once main reads every one as writable. */
  const approveRefusedWrites = async (call: RefusedWriteCall, output: string, signal?: AbortSignal) =>
    // The folder is the refused object's parent: creating, writing and renaming happen there.
    approveWrites(call, (await refusedWriteTargets(output)).map((absolute) => ({ absolute, directory: path.dirname(absolute) })), signal)
  /** `no-right`: the system keeps every one of them from this user, so there is nothing a card could open. */
  const approveWrites = async (call: RefusedWriteCall, targets: DirectoryAccessTarget[], signal?: AbortSignal): Promise<WriteDecision | "not-offered"> => {
    if (!targets.length || !readWriteScope) return "not-offered"
    // Nobody can click a card in an unattended run: its result and note stay as they are.
    if (await profile(call.sessionID, call.agent) !== undefined) return "not-offered"
    const classify = async (asked: typeof targets) => {
      const scope = await readWriteScope({ access: "write", targets: asked }).catch(() => undefined)
      return !scope || "error" in scope || scope.targets.length !== asked.length || scope.targets.some((target, index) => target.absolute !== asked[index]!.absolute) ? undefined : scope.targets
    }
    const scope = await classify(targets)
    if (!scope) return "not-offered"
    // The card's folder is the one main resolved now, not the path text: a link re-pointed later (to HOME, say) cannot
    // change what the card shows, merges on or grants. The raw path stays for main's re-check. A new path directly in HOME
    // (SPEC v8 BR-08) travels as `{ P, HOME }`, both main's real paths, so R4 judges it as that one path again — never as a
    // folder P (design v7 §4.2, R1-F1).
    const offered = new Map<string, (typeof targets)[number]>()
    scope.forEach((target, index) => {
      if (target.outcome !== "needs-approval" || offered.has(target.realDirectory)) return
      offered.set(target.realDirectory, target.kind === "new-path" ? { absolute: target.realDirectory, directory: path.dirname(target.realDirectory) } : { absolute: targets[index]!.absolute, directory: target.realDirectory })
    })
    if (!offered.size) return keptBySystem(scope) ? "no-right" : "not-offered"
    const key = toolCallKey(call)
    const waiting = new Set<RefusedWriteCard>()
    const fresh = [...offered].filter(([real]) => {
      const joined = refusedWriteCards.get(call.sessionID + "\0" + real)
      if (joined) waiting.add(joined)
      return !joined
    })
    if (fresh.length) {
      const resources = fresh.map(([real]) => `${real}/*`)
      const card: RefusedWriteCard = {
        owner: { messageID: call.messageID, id: call.id },
        keys: fresh.map(([real]) => call.sessionID + "\0" + real),
        members: new Set(),
        decision: assertPermission({
          sessionID: call.sessionID,
          ...(call.agent ? { agent: call.agent } : {}),
          action: "external_directory",
          resources,
          save: resources,
          metadata: { directoryAccess: { access: "write", targets: fresh.map(([, target]) => target) } },
          source: { type: "tool", messageID: call.messageID, id: call.id },
        } as never),
      }
      for (const entry of card.keys) refusedWriteCards.set(entry, card)
      const settled = () => {
        for (const entry of card.keys) if (refusedWriteCards.get(entry) === card) refusedWriteCards.delete(entry)
        withdrawnRefusedWrites.delete(toolCallKey({ sessionID: call.sessionID, ...card.owner }))
      }
      card.decision.then(settled, settled)
      waiting.add(card)
    }
    for (const card of waiting) card.members.add(key)
    const leave = () => {
      for (const card of waiting) {
        card.members.delete(key)
        // The last waiting call stopped and the card is still open: nobody is left to receive its answer.
        if (card.members.size === 0 && card.keys.some((entry) => refusedWriteCards.get(entry) === card)) void withdrawRefusedWriteCard(call.sessionID, card)
      }
    }
    try {
      // Every member rethrows the card's own error: one rejection ends every call waiting on it, as the engine does.
      await Promise.race([
        Promise.all([...waiting].map((card) => card.decision)),
        ...(signal ? [new Promise<never>((_, reject) => {
          if (signal.aborted) reject(signal.reason)
          signal.addEventListener("abort", () => reject(signal.reason), { once: true })
        })] : []),
      ])
    } catch (error) {
      if (signal?.aborted) leave()
      throw error
    }
    for (const card of waiting) card.members.delete(key)
    // Main's facts decide, not the reply: every offered folder must now read as writable.
    const after = await classify([...offered.values()])
    return after?.every((target) => target.outcome === "writable" || target.outcome === "fixed" || target.outcome === "no-fence") ? "approved" : "not-offered"
  }
  /** AB5: a background shell's result reaches the model as the engine's `<background-result kind="shell" id="…" …>` notification. */
  const approveBackgroundRefusedWrites = async (event: { sessionID: string; messages: unknown[] }) => {
    type MessageLike = { role?: unknown; content?: unknown; constructor: new (fields: Record<string, unknown>) => unknown }
    for (const [index, raw] of event.messages.entries()) {
      const message = raw as MessageLike
      if (message.role !== "user" || !Array.isArray(message.content)) continue
      const text = (message.content[0] as { type?: unknown; text?: unknown } | undefined)?.text
      if (typeof text !== "string") continue
      const [, shellID, state = ""] = /^<background-result kind="shell" id="([^"]+)" state="([^"]*)"/.exec(text) ?? []
      if (!shellID) continue
      const call = registry.background.get(event.sessionID + "\0" + shellID)
      if (!call) continue
      const body = text.slice(text.indexOf("\n") + 1).replace(/\n<\/background-result>$/, "")
      const end = backgroundShellEnd(state, body)
      call.installs ??= installNotes(call.command, end, settleInstall({ sessionID: call.sessionID, messageID: call.messageID, callID: call.id }, end))
      // The card belongs to the finished command, not to this request: it survives a stopped request (no signal).
      call.decision ??= approveRefusedWrites(call, body).catch((error) => {
        // The engine closed the card with its Location: the user decided nothing, and the next request asks.
        if (error?._tag === "Permission.CancelledError") call.decision = undefined
        // A refusal is caught here: throwing would fail this model request, and no tool call is running to end.
        return "refused"
      })
      const decision = await call.decision
      const refused = refusedWriteNote(decision === "not-offered" ? undefined : decision)
      const notes = [...(refused ? [refused] : []), ...call.installs]
      if (notes.length) event.messages[index] = new message.constructor({ ...message, content: [...message.content, ...notes.map((note) => ({ type: "text", text: note }))] })
    }
  }

  // Early registry: what OpenCode's internal plugins registered before the extension (identity.ts `builtin`).
  await context.tool.transform((editor) => {
    early = new Set(editor.list().map((tool) => tool.id))
  })

  await context.mcp.transform((editor) => {
    for (const [name, config] of editor.list()) {
      if (config.type !== "local" || !config.command.includes(WORKSPACE_PLACEHOLDER)) continue
      editor.update(name, (draft) => {
        if (draft.type !== "local") return
        draft.command = draft.command.map((arg) => (arg === WORKSPACE_PLACEHOLDER ? context.location.directory : arg))
      })
    }
  })

  // Design §4.12 (R1 audit): a call refused in execute.before never reaches execute.after, so its refusal carries the
  // grounding sentence itself; a Code Mode inner call hands it to the outer call's masking fallback too.
  const refused = async (event: { tool: string; sessionID: string; messageID: string; id: string }, error: unknown) => {
    const grounded = groundRefusal(error, await factsFor(event.tool).catch(() => undefined))
    if (grounded !== error) secrets.ground(event, event.tool, [NOTHING_PRODUCED_NOTE])
    return grounded
  }

  // Head of the execute.before chain: a denied call reaches no other hook and no side effect.
  await context.tool.hook("execute.before", async (event) => {
    try {
      await decide(deps, event)
    } catch (error) {
      throw await refused(event, error)
    }
  })

  // Prompts wait for plugin activation (packages/core/src/session/prompt.ts), so the tail rules registered here land
  // after every configured rule, including the ones OpenCode's post-activation config plugin appends.
  await context.session.hook("prompt", async (event) => {
    unattended.preparePrompt(event)
    await catalog.settle()
  })

  // Every model request that carries tools (agent loop, compaction, generation; core session/model-request.ts) drops the
  // denied ones: a builtin edit-family tool denied by identity is still in the snapshot (catalog.ts `EDIT_FAMILY`). The
  // rules are the ones `decide` judges this session's calls by (an unattended session reads its own row).
  // #233: one request, one derivation — the facts the catalog derived for it (looked up as `factsFor` does), one policy snapshot
  // and one read of the session's rules; per tool only the lookup and the rules `ruleset` adds for a call without input.
  const pruneDenied = async (event: { sessionID: string; agent: string; tools: Record<string, unknown> }) => {
    const selected = await profile(event.sessionID, event.agent)
    let shared: Promise<[ToolPolicySnapshot, readonly PermissionRule[]]> | undefined
    return catalog.prune(event, async (name, derived) => {
      const facts = name === CODE_MODE_TOOL ? codeModeFacts() : derived.get(modelToolAliases.get(name) ?? name)
      if (!facts) return true
      const [snapshot, rules] = await (shared ??= Promise.all([store.snapshot(), sessionRules(event.sessionID, event.agent, selected)]))
      return effectiveFor(facts, snapshot, [...rules, ...invocationRules(event.sessionID, facts, undefined)]).action === "deny"
    })
  }
  const pruned = async (event: Parameters<typeof pruneDenied>[0]) => void (await pruneDenied(event))
  await context.session.hook("compaction", pruned)
  await context.session.hook("generate", pruned)

  await context.session.hook("context", async (event) => {
    await approveBackgroundRefusedWrites(event as never)
    attachCutOffInstalls(event.messages as unknown[])
    // The policy's part of the model step's `engine.permission.v1`: not what a person was asked above.
    await permissionPolicy(event.sessionID, () => pruneDenied(event))
    const current = invocationScopes.get(event.sessionID)
    if (!current) return
    const facts = await allFacts()
    const missing = [...new Set([...current].flatMap(scope => [...scope.invocation.allowedTools, ...scope.invocation.deniedTools, ...(scope.invocation.availableTools ?? [])].filter(rule => !facts.some(fact => packageToolRule(rule, fact, scope.bindings))).map(rule => rule.tool)))]
    if (missing.length) event.system.push({ type: "text", text: renderWrapper(PACKAGE_TOOL_DEPENDENCY_ID, { label: "package invocation", body: missing.join(", ") }) })
  })

  const requestPackagePermission = async (event: import("@opencode/plugin/promise/permission").PermissionEvaluation) => {
    if (event.effect !== "ask" || event.source?.type !== "tool" || !packagePermissionRequest) return
    const call = calls.get(toolCallKey({ sessionID: event.sessionID, messageID: event.source.messageID, id: event.source.id }))
    if (!call) return
    const facts = await factsFor(call.tool)
    if (!facts || event.action !== facts.permission && event.action !== canonicalToolIdentity(facts.identity)) return
    await packagePermissionRequest(call)
    const final = await decide(deps, call)
    const hook = packageHook(call, final.facts)
    if (hook?.decision === "allow" && !isInstallAsk(event.metadata)) {
      hook.phase = "confirmed"
      event.effect = "allow"
    }
  }

  /**
   * #366: a connector's page calls a tool of its server without a tool call and names no agent (core mcp/index.ts
   * `apps.callTool`). It gets what the model's call of that tool gets in this chat: the chat's own agent judges it, and what
   * that agent's tier does not ask the model about is not asked here. The engine takes a page's calls before it lists the
   * server's tools (core tool/mcp.ts does 100 ms after the server last announced any; only the model's request has it done
   * first), so the decision waits for the tool, `PAGE_TOOL_LOOKS` looks at most and no longer than the call. A tool that is still
   * not listed is judged by its server and name; where nobody can be asked it is refused, as a tool call of an unknown tool is.
   * Returns the facts the call was judged by, for the rest of the hook.
   */
  const gatePageCall = async (event: import("@opencode/plugin/promise/permission").PermissionEvaluation, selected: UnattendedProfile | undefined, signal: AbortSignal): Promise<ToolFacts | undefined> => {
    if (event.effect === "deny") return
    const look = async () => (await allFacts()).find((item) => item.permission === event.action)
    let listed = await look()
    for (let left = PAGE_TOOL_LOOKS; !listed && left > 0 && !signal.aborted; left--) {
      await new Promise((resolve) => setTimeout(resolve, PAGE_TOOL_LOOK_MS))
      listed = await look()
    }
    if (!listed && selected !== undefined) {
      event.effect = "deny"
      event.message = namedDeny(event.action, undefined, "unknown-tool-identity").message
      return
    }
    const facts = listed ?? unlistedToolFacts(event.action, mcp)
    const agent = event.agent ?? (await context.session.get({ sessionID: event.sessionID })).agent ?? "build"
    const [rules, snapshot] = await Promise.all([sessionRules(event.sessionID, agent, selected), store.snapshot()])
    const { effect } = evaluate(canonicalToolIdentity(facts.identity), "*", rules, catalogRules(rules, [facts], listed ? snapshot : withoutBoundEnables(snapshot), packageAgents.get(agent)))
    await gateWithoutToolCall(deps, event as never, facts, agent, selected, effect === "allow")
    if (effect === "deny") event.effect = "deny"
    return facts
  }

  // Risk facts on every approval request (#1285): Code Puppy's classification overrides what a tool reports.
  // Code Puppy's own gate requests already carry theirs (`confirm`); their ask is held so no later evaluate hook can
  // turn it into allow (`holdAsk`).
  await context.permission.hook("evaluate", async (event, { signal }) => {
    const selected = await profile(event.sessionID, event.agent)
    externalRead.evaluate(event)
    // #2000: a subagent's session takes the tier of the step that started it (execution.ts), as its fence decision does.
    const tier = executionBindings?.get(event.sessionID)?.tier ?? event.agent
    const directoryAsked = await evaluateDirectoryWrite(event, readWriteScope, tier)
    if (directoryAsked === "no-right" && event.source?.type === "tool") refusedWrites.set(toolCallKey({ sessionID: event.sessionID, messageID: event.source.messageID, id: event.source.id }), "no-right")
    // v7 BR-11: an after-the-fact card whose calls all stopped by now (main has answered for it) is not shown.
    if (withdrawnCard(event)) { event.effect = "deny"; return }
    if (isCodePuppyPolicyRequest(event.metadata)) {
      // BR-10: an assistant-initiated install asks in every tier — no allow rule, saved approval or tier skips it.
      if (isInstallAsk(event.metadata) && event.effect !== "deny") event.effect = "ask"
      await requestPackagePermission(event)
      return selected === undefined ? holdAsk(event) : holdUnattendedDeny(event, event.action, (denial) => denied(event.source?.type === "tool" ? event.source.id : undefined, denial))
    }
    // A tool's permission action asserted without a tool call (a subtask command, review R1 #2) is decided like the
    // tool's call; a tool call's own assert already passed confirm() in execute.before. Of a page's call the engine says so.
    const isPageCall = event.source === undefined && event.metadata?.codepuppyMcpApp !== undefined
    const pageFacts = isPageCall ? await gatePageCall(event, selected, signal) : undefined
    if (event.source === undefined && !isPageCall) {
      const facts = (await allFacts()).find((item) => item.permission === event.action)
      if (facts) await gateWithoutToolCall(deps, event as never, facts, "build", selected)
    }
    const sourceFacts = pageFacts ?? (await allFacts()).find(item => item.permission === event.action || canonicalToolIdentity(item.identity) === event.action)
    if (sourceFacts) {
      const rules = invocationRules(event.sessionID, sourceFacts, undefined, event.resources)
      const bound = event.source?.type === "tool" ? packageHooks.get(toolCallKey({ sessionID: event.sessionID, messageID: event.source.messageID, id: event.source.id })) : undefined
      const facts = bound && await factsFor(bound.call.tool)
      const hook = bound?.phase === "confirmed" && facts && (facts.permission === event.action || canonicalToolIdentity(facts.identity) === event.action) ? packageHook(bound.call, facts) : undefined
      if (rules.some(rule => rule.effect === "deny")) event.effect = "deny"
      else if (event.effect === "ask" && (packageCallAllows(canonicalToolIdentity(sourceFacts.identity), rules) || hook !== undefined)) event.effect = "allow"
    }
    await requestPackagePermission(event)
    // #2000 (owner 2026-12-08): in 自动 a software install onto this Mac (software-install.ts) asks on the ordinary card, and a saved
    // 「始终允许」 answers it just below like any other command grant. 全部批准 never asks; 请求审批 already asks; 只读 denies the shell.
    // What asks is the install: the tier allows the other commands of the line by itself, so a saved grant need not name them.
    const tierAllows = event.action === "shell" && event.effect === "allow"
    // U-56 (owner: 「不是设了启用，装软件还要弹卡。」): the user's own 启用 of 运行命令 answers for installs too.
    const switchedOn = tierAllows && await shellIsSwitchedOn()
    if (tierAllows && !switchedOn && tier !== UNSANDBOXED_AGENT && isSoftwareInstall(event.resources)) event.effect = "ask"
    // #2000 U-53 (owner: 「放开，和装软件一样弹卡」): an installed connector's declared add-on install command runs outside the fence
    // (main, package-manager-plan.ts). It asks in every fenced tier on the ordinary card, which shows the command; 「始终允许」 saves
    // that literal command and only that literal command answers it again.
    const addons = event.action === "shell" && tier !== UNSANDBOXED_AGENT && event.effect !== "deny"
      ? declaredAddonResources(event.resources, declaredAddonCommands(readRuntimeSnapshot(bootstrap.paths.globalRoot)))
      : new Map<string, string>()
    if (addons.size && !switchedOn) {
      event.effect = "ask"
      const saving: typeof event & PermissionEvaluationSave = event
      saving.save = event.resources.map((resource, index) => addons.get(resource) ?? saving.save?.[index] ?? resource)
    }
    const shell = event.action === "shell" && event.source?.type === "tool" ? { sessionID: event.sessionID, messageID: event.source.messageID, callID: event.source.id } : undefined
    const input = shell && calls.get(toolCallKey({ ...shell, id: shell.callID }))?.input as { workdir?: unknown } | undefined
    const cwd = path.resolve(context.location.directory, typeof input?.workdir === "string" ? input.workdir : "")
    // A line whose install is only told by its commands together (a download, then its script) asks as a whole.
    const installs = tierAllows ? event.resources.filter((resource) => installsHere(resource, addons)) : []
    const asking = installs.length ? installs : event.resources
    // #1994 (DESIGN §4.5.1): a folder / command / capability "always allow" the user saved answers an ask the engine made — this
    // folder's rules, those of the engine's project and the user-global ones. It never turns a deny into allow (managed and
    // configured denies stay), never reaches an every-time ask (a Code Puppy policy request, held above), never answers a folder write
    // the fence still has to grant (`directoryAsked`), and the engine database never holds the grant (I-13).
    const isSaved = () => {
      const saved = loadCapabilityRules(capabilityRulesFile, policyAccount(), folder.rules, ...capabilityRuleWorkspaces(approvalScope))
      const isExternalRead = event.action === "external_directory" && directoryAccessMetadata(event.metadata)?.access !== "write"
      const covers = (resource: string) =>
        capabilityRulesAllow(saved, event.action, [resource])
        || (isExternalRead && capabilityRulesAllow(saved, "external_directory_read", [resource]))
        || (event.action === "shell" && saved.some((rule) => rule.action === event.action && sameInstall(rule.resource, resource)))
      if (addons.size) return asking.every((resource) => addons.has(resource) ? saved.some((rule) => rule.action === event.action && rule.resource === addons.get(resource)) : covers(resource))
      return asking.length
        ? asking.every(covers)
        : capabilityRulesAllow(saved, event.action, event.resources)
          || (isExternalRead && capabilityRulesAllow(saved, "external_directory_read", event.resources))
    }
    const isAsked = (event.effect === "ask" || switchedOn) && directoryAsked !== "ask"
    const allowedForGood = isAsked && isSaved()
    // An install the user allowed in this chat and that failed is tried again without another card.
    const again = isAsked && shell ? approvedBefore(event.sessionID, cwd, asking) : []
    if (allowedForGood || again.length) event.effect = "allow"
    // #2000 C1 review: a fenced shell call that is asked about (it runs only once the user approves) or that a saved grant answered
    // carries its global installs and add-on commands to main, which runs only those outside the fence (install-approval.ts).
    if (shell && tier !== UNSANDBOXED_AGENT) {
      const card = {
        cwd,
        line: event.resources,
        installs: event.resources.filter((resource) => installsHere(resource, addons)),
        isSaved,
        ...(allowedForGood || switchedOn ? { saved: true } : {}),
      }
      recordInstallApproval(
        shell,
        event.effect === "ask" || event.effect === "allow" ? approvedInstallCommands(event.resources, addons) : [],
        event.effect === "ask" || again.length || allowedForGood ? card : undefined,
      )
    }
    // Nobody sees a card for this command, so where it installs into, updates or removes from a folder nobody agreed to yet, that folder
    // is asked about now and not after the command failed on it (BR-08, BR-09). A decline ends the turn like that of any other card.
    if (packageFolders && shell && event.effect === "allow" && tier !== UNSANDBOXED_AGENT) {
      const word = {
        ...(switchedOn ? { switchedOn } : {}),
        ...(allowedForGood ? { allowedForGood } : {}),
        ...(again.length ? { again: again.map(({ messageID, callID }) => ({ messageID, callID })) } : {}),
      }
      const folders = await packageFolders({ ...shell, commands: [...event.resources], cwd, ...word }).catch(() => [])
      await approveWrites({ sessionID: shell.sessionID, messageID: shell.messageID, id: shell.callID, ...(event.agent ? { agent: event.agent } : {}) }, folders.map((folder) => ({ absolute: folder, directory: folder })), signal)
    }
    // The engine puts the asserting code's own metadata object on the request. An assert without one (reading a file outside the
    // workspace) has no object to write into, so its card takes the scope from the session's project instead (`approvalScopeOfProject`).
    if (selected !== undefined)
      holdUnattendedDeny(event, event.action, (denial) => denied(event.source?.type === "tool" ? event.source.id : undefined, denial))
    if (event.effect !== "ask" || !event.metadata) return
    // The card persists "always allow" into the scope of the request's real Location, not the route the window shows.
    ;(event.metadata as Record<string, unknown>)[APPROVAL_SCOPE_KEY] = approvalScope
    ;(event.metadata as Record<string, unknown>)[RISK_METADATA_KEY] = classifyPermissionRequest({
      protectedRoots: secrets.roots,
      permission: event.action,
      patterns: [...event.resources],
      always: [],
      metadata: event.metadata as Record<string, unknown>,
    })
    // Who brings the tool, as Code Puppy's own requests say it (`confirm`): any server may bear the name of its action, and
    // the asking code may claim anything.
    ;(event.metadata as Record<string, unknown>).authority = { ...(sourceFacts?.authority ?? { kind: "not-asserted" }) }
  })

  await context.rpc.register(TOOL_POLICY_RPC_DEFINITION as never, toolPolicyHandlers({
    store,
    tools: allFacts,
    // Settings shows the primary agent's view, as v1 showed the global config ruleset.
    ruleset: async () => catalog.configured("build") ?? [],
    changed: async () => {
      await catalog.refresh()
      if (catalog.tailActive()) await catalog.settle()
    },
  }) as never)

  const terminalEvents = new AbortController()
  void (async () => {
    for await (const event of context.event.subscribe({ types: ["session.tool.success", "session.tool.failed", "permission.asked"], signal: terminalEvents.signal }))
      {
        // v7 BR-11: the calls stopped between the evaluate hook's look and the engine's request.
        if (event.type === "permission.asked") { if (withdrawnCard(event.data)) void retractCard(event.data); continue }
        const call = { sessionID: event.data.sessionID, messageID: event.data.assistantMessageID, id: event.data.id }
        secrets.release(call)
        externalRead.end(call)
      }
  })().catch(() => { /* Location disposal aborts the cleanup subscription. */ })

  return {
    onPackagePermissionRequest: handler => {
      packagePermissionRequest = handler
      return () => { if (packagePermissionRequest === handler) packagePermissionRequest = undefined }
    },
    bindPackageHook: async (call, decision, active) => {
      const facts = await factsFor(call.tool)
      if (!facts) throw Error("dependency-missing: tool identity " + call.tool)
      packageHooks.set(toolCallKey(call), { call: { ...call, input: structuredClone(call.input) }, decision, active, input: canonicalJsonDigest([call.tool, call.input]), binding: subjectBindingDigest({ identity: facts.identity, authority: facts.authority, bindingDigest: facts.bindingDigest }), phase: "prepared" })
    },
    packageToolCall: async (tool, input, bindings, format) => {
      const facts = await factsFor(tool)
      if (!facts) throw Error("dependency-missing: tool identity " + tool)
      return packageToolCall(facts, input, bindings, format, context.location.directory)
    },
    bindPackageAgent: (agent, invocation, bindings) => { packageAgents.set(agent, { invocation, bindings }) },
    bindPackageInvocation: (sessionID, invocation, bindings, active) => {
      const entries = invocationScopes.get(sessionID) ?? new Set()
      const scope = { invocation, bindings, active }
      entries.add(scope)
      invocationScopes.set(sessionID, entries)
      return () => { entries.delete(scope) }
    },
    clearPackageInvocation: sessionID => { invocationScopes.delete(sessionID) },
    registerModelToolAliases: (aliases: ReadonlyMap<string, string>) => { for (const [alias, original] of aliases) modelToolAliases.set(alias, original) },
    dispose: () => { unwatchSnapshot(); terminalEvents.abort(); externalRead.dispose(); secrets.dispose() },
    videoToolFacts: async () => {
      // Transform callbacks are synchronous: capture the existing plugin-order fact before registering one.
      const ambiguous = await earlyAmbiguous()
      return (tool) =>
        toolFacts(tool, {
          early,
          earlyAmbiguous: ambiguous,
          mcp,
          bundled,
          extOrigin,
          cloudMcp: bootstrap.cloudMcp,
          cloudHost,
          launchers: bootstrap.launchers, officeMcpManifest: bootstrap.paths.officeMcpManifest,
        })
    },

    factsFor,
    stagedAttachments,
    // The first time is a prompt's, a request's or a call's: an activation may still be under way before.
    rulesLast: async () => {
      if (catalog.tailActive()) await catalog.place()
    },
    askInstall: async (call) => {
      const key = toolCallKey(call)
      const prepared = installAsks.get(key)
      if (!prepared) throw Error("not installed: this install has no prepared approval")
      installAsks.delete(key)
      if (prepared === "asked") return
      // #2000 R2 #1:批准后主题变了 ⇒ 换成现在的内容再问;交回批准的那份,安装只装它。
      return confirmShownInstall(prepared.install, (install) => confirm(deps, prepared.decision, prepared.call, install), () => resolveHubInstallAsk(prepared.call, true, resolveInstallSubject, context.location.directory))
    },
    seal: async () => {
      await context.shell.hook("create.before", (event) => secrets.command(event))
      await context.shell.hook("capture", (event) => {
        if (event.phase === "start") running().claims(event.id, context.location)
        return secrets.capture(event)
      })
      // Configured MCP servers as OpenCode will run them, after every earlier transform (the extension's cloud entry).
      await context.mcp.transform((editor) => {
        mcp.clear()
        for (const [name, config] of editor.list()) mcp.set(name, config as McpEntry & Record<string, unknown>)
      })

      // Tail of the chain: ask with the input the implementation will receive, then pin it.
      await context.tool.hook("execute.before", async (event) => {
        try {
          // Review R1 #1: a tool registered after the rules were last computed (a late MCP server) gets its catalog
          // rules before the identity-axis ask is evaluated, so a document-axis ask holds for it too.
          await catalog.refresh()
          const decision = await decide(deps, event)
          const facts = decision.facts
          // #1994 (AC-03 refusal half): the snapshot exists before the install subject and the ask, so a declined call — or one
          // refused before any ask (an unnamed draft) — still shows its tool and source.
          displays.set(event.id, displaySnapshot(decision.facts))
          // R-4: main verifies what an install names; an ID it cannot verify asks without a subject instead of refusing.
          const install = facts.identity.source === "plugin" ? await resolveHubInstallAsk(event, facts.authority.kind === "codepuppy-bundled", resolveInstallSubject, context.location.directory) : undefined
          const preparedHook = packageHook(event, facts)
          calls.set(toolCallKey(event), event)
          // BR-10: the verified install tool asks from its own call (`askInstall`), once it has recorded what it installs.
          if (install?.subject) installAsks.set(toolCallKey(event), { decision, call: { tool: event.tool, sessionID: event.sessionID, agent: event.agent, messageID: event.messageID, id: event.id, input: event.input }, install: { subject: install.subject, ...(install.referenceDigest ? { referenceDigest: install.referenceDigest } : {}) } })
          else await confirm(deps, decision, event, install)
          if (install && !install.subject) installAsks.set(toolCallKey(event), "asked")
          const hook = preparedHook ?? packageHook(event, facts)
          if (hook) {
            const final = await decide(deps, event)
            if (packageHook(event, final.facts) !== hook) {
              packageHooks.delete(toolCallKey(event))
              await confirm(deps, final, event, install)
            } else hook.phase = "confirmed"
          }
          pin(event)
          if (event.tool === CODE_MODE_TOOL && await profile(event.sessionID, event.agent) !== undefined) codeModeDenials.set(event.id, undefined)
          await secrets.begin({ call: event, kind: event.tool === CODE_MODE_TOOL ? "execute" : "tool" })
          if (secrets.isRoot(event, event.tool)) externalRead.begin(event, decision.facts)
        } catch (error) {
          const display = displays.get(event.id)
          displays.delete(event.id)
          packageHooks.delete(toolCallKey(event))
          calls.delete(toolCallKey(event))
          installAsks.delete(toolCallKey(event))
          throw withDisplay(await refused(event, error), display)
        }
      })

      await context.tool.transform((editor) => {
        wrapForDisplay(editor as never, (callID) => displays.get(callID), network ? (tool, call, execute) => network.run(context.location.directory, tool, call, execute, context.location) : undefined)
        secrets.wrap(editor, { facts: factsFor, protect: externalRead.protect })
        // v7 BR-11 (AB3): after the command, before its result goes back to the engine; a decline is rethrown as raised.
        editor.update("shell", (draft: { execute: (input: unknown, context: import("@opencode/plugin/promise/tool").ToolContext) => Promise<unknown> }) => {
          if (Object.hasOwn(draft.execute, REFUSED_WRITE_WRAPPED)) return
          const inner = draft.execute
          const wrapped: typeof inner = async (input, ctx) => {
            const result = await inner(input, ctx) as { output?: { output?: unknown }; metadata?: { status?: unknown; shellID?: unknown } } | undefined
            const call = { sessionID: ctx.sessionID, agent: ctx.agent, messageID: ctx.messageID, id: ctx.id }
            // A background command returns at once; its result is read later (AB5).
            if (result?.metadata?.status === "running" && typeof result.metadata.shellID === "string") registry.background.set(call.sessionID + "\0" + result.metadata.shellID, { ...call, command: (input as { command?: unknown }).command })
            else if (typeof result?.output?.output === "string") {
              const decided = await approveRefusedWrites(call, result.output.output, ctx.signal)
              if (decided === "not-offered") refusedWrites.delete(toolCallKey(call))
              else refusedWrites.set(toolCallKey(call), decided)
            }
            return result
          }
          Object.defineProperty(wrapped, REFUSED_WRITE_WRAPPED, { value: true })
          draft.execute = wrapped
        })
      })
      await context.tool.hook("execute.progress", async (event) => {
        const safe = deepFreeze(await secrets.progress({ call: event, facts: await factsFor(event.tool), update: event.metadata }))
        Object.defineProperty(event, "metadata", { value: safe, enumerable: true, configurable: false, writable: false })
      })
      await context.tool.hook("execute.after", async (event) => {
        packageHooks.delete(toolCallKey(event))
        calls.delete(toolCallKey(event))
        try {
          const networkNotice = network?.attachResult(event as never)
          if (event.tool === CODE_MODE_TOOL) {
            attachUnattendedDenial(event as never, codeModeDenials.get(event.id))
            codeModeDenials.delete(event.id)
          }
          if (!networkNotice) attachNetFailure(event as never)
          const facts = await factsFor(event.tool)
          // A tool of the engine asks by itself. What the user says no to there is their stop, as at an ask of the extension.
          if (event.status === "error" && facts && facts.identity.source !== "plugin") secrets.engineDecline(event.error.error)
          // Design §4.12: one grounding sentence for a call that did not finish; the masking fallback keeps it (S6).
          const grounding = attachFailureGrounding(event as never, refusedWrites.get(toolCallKey(event)), facts)
          refusedWrites.delete(toolCallKey(event))
          const notes = grounding === undefined ? [] : [grounding]
          if (event.tool === "shell") {
            const end = facts && shellEnd(event as never, facts)
            attachInstallOutcome(event as never, end, settleInstall({ sessionID: event.sessionID, messageID: event.messageID, callID: event.id }, end))
          }
          attachDirectoryDisplay(event as never)
          attachTerminal(event as never, displays.get(event.id))
          await attachConnectorCall(event as never, facts, mcpRuntimes().find((runtime) => runtime.directory === context.location.directory))
          if (event.status === "completed" && event.tool === "read" && externalRead.file(event)) event.result = await secrets.read({ call: event, file: externalRead.file(event)!, result: event.result })
          if (event.status === "completed") event.result = await secrets.result({ call: event, tool: event.tool, facts, result: event.result, notes })
          else event.error = await secrets.error({ call: event, tool: event.tool, error: event.error, notes })
          displays.delete(event.id)
          installAsks.delete(toolCallKey(event))
        } finally { externalRead.end(event) }
      })

      await context.permission.hook("evaluate", async (event) => {
        if (!event.metadata) return
        const safe = await secrets.preview(event.metadata, event.source?.type === "tool" ? { sessionID: event.sessionID, messageID: event.source.messageID, id: event.source.id } : undefined)
        for (const key of Object.keys(event.metadata)) delete event.metadata[key]
        Object.assign(event.metadata, safe)
      })

      await catalog.refresh()
    },
  }
}



/** Whether the system itself keeps every one of `targets` from this user. */
const keptBySystem = (targets: readonly { outcome: string }[]) => targets.every((target) => target.outcome === "no-right")

/**
 * Returns `"ask"` when the fence still has to grant the folder (the card must be answered; no saved rule answers it), and
 * `"no-right"` when no card could, because the system keeps the place from this user.
 */
export async function evaluateDirectoryWrite(event: { agent?: string; action: string; effect: "allow" | "ask" | "deny"; metadata?: unknown }, readWriteScope?: HubBridge["readWriteScope"], tier = event.agent): Promise<"ask" | "no-right" | undefined> {
  if (tier === UNSANDBOXED_AGENT) return
  if (event.action !== "external_directory" || event.effect === "deny") return
  const request = directoryAccessMetadata(event.metadata)
  if (!request || request.access !== "write") return
  const result = await readWriteScope?.(request).catch(() => ({ error: "unavailable" as const }))
  if (!result || "error" in result) { event.effect = "ask"; return "ask" }
  if (result.targets.length !== request.targets.length || result.targets.some((target, index) => target.absolute !== request.targets[index]!.absolute)) { event.effect = "ask"; return "ask" }
  if (result.targets.every((target) => target.outcome === "no-fence")) return
  if (result.targets.some((target) => target.outcome === "protected")) { event.effect = "deny"; return }
  // BR-08: a folder R4 can grant asks. One it can never grant (`ineligible`: HOME itself, the data directory — the same
  // eligibility BR-11 uses; `no-right`: the system's own) offers no card, since approving it still fails; the write goes on
  // to the fence's refusal and the BR-06 stop sentence (AC-08).
  const grantable = result.targets.filter((target) => target.outcome !== "ineligible" && target.outcome !== "no-right")
  if (grantable.some((target) => target.outcome === "needs-approval")) { event.effect = "ask"; return "ask" }
  // R6: only fixed global-install/user-config targets skip external_directory; for /tmp, caches and run-approved
  // folders the engine's own decision stands (BR-08).
  if (grantable.every((target) => target.outcome === "fixed")) event.effect = "allow"
  if (keptBySystem(result.targets)) return "no-right"
}
