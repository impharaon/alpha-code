// alpha-code's brand identity + per-session capability awareness, injected globally as an opencode
// instruction file by the sidecar (see sidecar.ts → injectCodePuppyConfig).
//
// Scope discipline: this layer sets the product name and only *informs* the agent which
// codepuppy-specific capabilities are live in THIS session. It must NOT re-tune coding behavior — that
// rides on opencode's behavior-tuned base prompt, and (when opted in) on the separate, explicitly
// behavior-changing codepuppy-behavior layer (see codepuppy-behavior.ts, ADR-015). Capability lines are
// purely factual ("X is available"), never instructions on how to write code.

export interface CodePuppyCapabilities {
  /**
   * 这一轮模型的工具表里**至少有一个** web search 工具(本地 keyless `websearch` 或云
   * `cloud_web_search`)。两条腿都对**每个** provider 可见,所以提示里那句
   * "not just the default provider" 对两条腿都成立(`#1414` 勘破 §3.2)。
   */
  websearch?: boolean
  /**
   * `#1897`(ADR-055,ADR-005 第 0 层):云能力就绪态为 `ready`(已登录、凭据不在续期)。为真时提示列出这一轮模型工具表里的
   * 原生 `cloud_*`(名单由调用方作为 {@link buildCodePuppyIdentity} 的第二个参数传入,本模块零 import);为假时提示说云工具存在、
   * 要先调 `codepuppy_access`。与对话用平台还是自带密钥无关。
   */
  cloudReady?: boolean
  /**
   * SPEC-computer-use BR-08(ADR-005 第 0 层):随包「桌面操控」包已安装且启用 —— 这一轮模型工具表里有 `codepuppy-computer-use_*`。
   * 由调用方按 main 已提交的运行时快照算好(包启停后随显式文件刷新重写)。
   */
  computerUse?: boolean
}

/**
 * 把「工具表的在场性」折成提示里的能力事实。`#1414` 基线 §三 **S4**:提示里声称的能力必须与
 * 模型工具表里的在场性一致。本函数曾经自己读 `CODEPUPPY_WEBSEARCH_DISABLE` / `OPENCODE_ENABLE_EXA`
 * 再判一遍(勘破 §6 点名的第四处各算各的,与真闸不同源 ⇒ 可以「提示说有、工具表里没有」),
 * 现在**不再自己判**:入参就是两条腿各自的在场性,由唯一算得出它们的那一处
 * (`codepuppy-config-injection.ts`,它握着判据并消费真闸的 deny 判决)算好送进来。
 * 本模块必须保持**零 import**(ext 的登记簿直接 import 它,拖进 main 世界违反 ADR-006),
 * 所以同源的保证只能落在调用点 + 四格闸门 `websearch-prompt-tool-parity.test.ts`。
 */
export function buildCodePuppyCapabilities(input: {
  /** 本地 keyless `websearch` 这一轮在不在模型工具表里。 */
  localWebSearch: boolean
  /** 云 `cloud_web_search` 这一轮在不在模型工具表里、且可用。 */
  cloudWebSearch: boolean
  /** 主进程的云能力就绪态(`CloudAccessStateV1`;本模块零 import,所以写成字面量联合)。 */
  cloudAccess: "ready" | "recovering" | "logged-out"
  /** 随包桌面操控包已安装且启用(运行时快照)。 */
  computerUse?: boolean
}): CodePuppyCapabilities {
  return {
    websearch: input.localWebSearch || input.cloudWebSearch,
    cloudReady: input.cloudAccess === "ready",
    computerUse: input.computerUse === true,
  }
}

/**
 * @param cloudTools 这一轮模型工具表里的原生 `cloud_*` 工具名(调用方从 schema 的 `CLOUD_NATIVE_TOOLS` 减去本轮被拒的)。
 *   只在 `caps.cloudReady` 时写进提示。
 */
export function buildCodePuppyIdentity(caps: CodePuppyCapabilities = {}, cloudTools: readonly string[] = []): string {
  const out: string[] = [
    "# Code Puppy",
    "",
    // REQ-062 T2:不再向模型披露底层引擎名("built on opencode" 是「自称 alpha-code (opencode)」
    // 的另一半根因;引擎名对回答"这是什么产品"没有正向价值)。
    "You are running inside **Code Puppy**, a macOS coding agent.",
    'When the user asks what app, product, or tool this is, refer to yourself as "Code Puppy".',
  ]

  const capLines: string[] = []
  if (caps.websearch)
    capLines.push(
      "- Web search is enabled for every model in this app (not just the default provider) — reach for it whenever a task needs current or external information.",
    )
  if (caps.cloudReady && cloudTools.length > 0)
    capLines.push(
      `- Code Puppy cloud tools are ready for the signed-in account: ${cloudTools.map((name) => `\`${name}\``).join(", ")}. Billed ones charge that account per call; \`cloud_account_status\` is free and shows the allowance. A task started with \`cloud_dispatch\` posts its files back to this session by itself.`,
    )
  else
    capLines.push(
      "- Code Puppy has built-in cloud tools (`cloud_*`). They need a signed-in Code Puppy account and were not ready when this engine started: call `codepuppy_access` to check before relying on any of them.",
    )

  if (caps.computerUse)
    capLines.push(
      '- Computer use is on: call `tools["codepuppy-computer-use"].<tool>(…)` inside `execute` to read and operate app and browser windows in the background. Load the `computer-use` skill, then start read-only with `tools["codepuppy-computer-use"].list_windows({})`.',
    )

  if (capLines.length) out.push("", "## Capabilities available this session", ...capLines)

  out.push(
    "",
    "This note sets the product name and the capability facts above. In every other respect behave exactly as configured — do not change your coding behavior here.",
  )
  return out.join("\n") + "\n"
}

// Backwards-compatible default with no capabilities asserted. Prefer buildCodePuppyIdentity(caps).
export const CODEPUPPY_IDENTITY_MD = buildCodePuppyIdentity()
