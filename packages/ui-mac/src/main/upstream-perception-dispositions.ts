/**
 * DESIGN-desktop-sole-authority-and-ux §4.1.4 (#1994): every upstream capability that can reach the model or the user,
 * each with what Code Puppy does with it. One closed set, one row per ID and surface digest — no wildcard or default row.
 * `classifyUpstreamCapabilities` passes only when the engine's actual inventory equals this set row for row; a missing,
 * new, renamed or changed capability is an `unclassified upstream capability` until someone decides its disposition.
 *
 * Main owns this ledger; `@codepuppy/ext` reads the rehomed tool namespaces from it (`upstream-rehome.ts`, identity).
 * The digests are produced by `upstream-perception-dispositions.test.ts`, which activates every internal plugin of the
 * real engine (before the hosted Console exclusion) twice — with the flags Code Puppy ships and with every flag on, so a
 * flag-gated surface (artifacts, Code Mode agents) is pinned as it reads when enabled; a surface the two readings disagree
 * on has the digest of both — and hashes, after normalising the project and home paths:
 *   · plugin         — the commands it adds (name, description, the prompt each one sends), the agents it adds, and
 *                      the system parts its own `context` hooks produce for one probe model per prompt family;
 *   · skill          — name, description and body (a runtime diagnostics section is per machine and left out);
 *   · tool-namespace — the namespace description and every tool's model-visible definition and options.
 * Upstream refresh: rerun that test, read each delta, decide its disposition here (runbook upstream-update.md).
 */

export type UpstreamDisposition =
  | { readonly kind: "absorb-to-codepuppy-skill"; readonly targetSkill: string }
  | { readonly kind: "rehome-to-codepuppy-tool"; readonly targetNamespace: "codepuppy" }
  | { readonly kind: "core-engine-internal" }
  | { readonly kind: "retire-upstream-only"; readonly reason: string }
export type UpstreamCapability =
  | { readonly kind: "plugin"; readonly id: string; readonly surfaceDigest: string }
  | { readonly kind: "skill"; readonly id: `skill://${string}`; readonly surfaceDigest: string }
  | { readonly kind: "tool-namespace"; readonly id: string; readonly surfaceDigest: string }
export type UpstreamPerceptionDisposition = {
  readonly capability: UpstreamCapability
  readonly disposition: UpstreamDisposition
}

const ENGINE: UpstreamDisposition = { kind: "core-engine-internal" }
const REHOMED: UpstreamDisposition = { kind: "rehome-to-codepuppy-tool", targetNamespace: "codepuppy" }
const retire = (reason: string): UpstreamDisposition => ({ kind: "retire-upstream-only", reason })
const absorb = (targetSkill: string): UpstreamDisposition => ({ kind: "absorb-to-codepuppy-skill", targetSkill })
const PROVIDER_OR_UPSTREAM_SHELL = retire("Not loaded: models and providers come from Code Puppy's catalog, and the upstream shell's sources are not used (UPSTREAM_ONLY_PLUGINS, I-46).")
const HELD = retire("New in OpenCode 2.6.7 and not offered yet: it acts outside what Code Puppy's approvals and tiers cover today, so it stays out until the owner decides (HELD_UPSTREAM_PLUGINS).")
const plugin = (id: string, surfaceDigest: string, disposition: UpstreamDisposition): UpstreamPerceptionDisposition => ({ capability: { kind: "plugin", id, surfaceDigest }, disposition })
const skill = (id: `skill://${string}`, surfaceDigest: string, disposition: UpstreamDisposition): UpstreamPerceptionDisposition => ({ capability: { kind: "skill", id, surfaceDigest }, disposition })
const toolNamespace = (id: string, surfaceDigest: string, disposition: UpstreamDisposition): UpstreamPerceptionDisposition => ({ capability: { kind: "tool-namespace", id, surfaceDigest }, disposition })

/** The empty namespace is registered under this fixed key. */
export const DEFAULT_TOOL_NAMESPACE = "<default>"

export const UPSTREAM_PERCEPTION_DISPOSITIONS: readonly UpstreamPerceptionDisposition[] = [
  plugin("opencode.tool.input.repair", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.config.worktree", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.config.mcp", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.mcp.codemode.defaults", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.wellknown", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.vcs.git", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.agent", "sha256:af82925e9760a3e5ee51772b2537fe2b46a725a3e632e314cf5a318500e493ad", ENGINE),
  plugin("opencode.fork-notice", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.home-memory", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", HELD),
  plugin("opencode.plan", "sha256:83ba6f522140b2ca323aef71b02c1a3fdebab5e98e40d8e0bae800e3c5588b2c", ENGINE),
  plugin("opencode.command", "sha256:8764518ab1b6ca3ada61eac927b0e272ed1e5d479ae155e7b9802f48cdfc1fbe", ENGINE),
  plugin("opencode.goal", "sha256:102b6239983b95c31cdbbeead8dc2cbe2032644829078f313fc1199d5762a88d", ENGINE),
  plugin("opencode.skill", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", retire("Its two skills are distilled into Code Puppy skills (customize-codepuppy, codepuppy-diagnostics); the plugin is removed.")),
  plugin("opencode.vcs.hg", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.models.dev", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.amazon.bedrock", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.azure", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.bifrost", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.cerebras", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.chatgpt", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.cloudflare.ai.gateway", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.cloudflare.workers.ai", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.databricks", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.digitalocean", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.github.copilot", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.gitlab", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.google-ai-plan", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.google.vertex", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.kilo", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.kong", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.litellm", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.llmgateway", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.lmstudio", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.modal", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.neon", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.nvidia", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.ollama", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.opencode", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", retire("OpenCode Console is excluded before the generation is built (ADR-053); models come from Code Puppy's catalog.")),
  plugin("opencode.provider.snowflake.cortex", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.openai", "sha256:c0e636afce7bb9821022cfb70cc808864afa2197e93be394dd5c92cd27a51d69", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.openai.persistent-reminders", "sha256:c0e636afce7bb9821022cfb70cc808864afa2197e93be394dd5c92cd27a51d69", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.openai-context-caps", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.openrouter", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.poe", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.portkey", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.prompt-cache-key", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.sap.ai.core", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.vllm", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.xai", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.zenmux", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.claude-context-caps", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.claude-agent", "sha256:9424a9a387b2d0268f2a7e1e26904a6d11441b33aef5e58bf1e502a9e8b35586", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.websearch.exa", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.websearch.firecrawl", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.websearch.parallel", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.websearch.perplexity", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.websearch.tavily", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.websearch.tinyfish", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.tool.patch", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.prompt.openai", "sha256:4d1cbe71f2145c8c1d99e55dd6b6f41142dc711c5336d33ad5a956593ff1ba5b", ENGINE),
  plugin("opencode.prompt.anthropic", "sha256:1def42eb5059e779b52031d5a96a4a96915ad5af28b5d29b738f1bddad6ef72c", ENGINE),
  plugin("opencode.prompt.arcee", "sha256:2984c6470eebf47d53e5018260138ab5b261d60145eb6d3403273267fe5f7496", ENGINE),
  plugin("opencode.prompt.meta", "sha256:43df2ebe87a11795ee5989d4a21cb1788574a517c2ecb0290f35920f21d9ac67", ENGINE),
  plugin("opencode.prompt.kimi", "sha256:9c62df1e044cd256ac9dc63ec375bc09000628384032344b9ec2396e9bb5c871", ENGINE),
  plugin("opencode.prompt.verbosity", "sha256:c0e636afce7bb9821022cfb70cc808864afa2197e93be394dd5c92cd27a51d69", ENGINE),
  plugin("opencode.prompt.identity", "sha256:c83d7e8815447e6114bf74cdb444b5696990762922a54068fc9dc745b112b3ad", ENGINE),
  plugin("opencode.tool.edit", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.tool.env-secret", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", HELD),
  plugin("opencode.tool.glob", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.tool.grep", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.tool.image-generate", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.tool.video-generate", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", HELD),
  plugin("opencode.tool.classify", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", HELD),
  plugin("opencode.tools", "sha256:16997ab96b1d42156185a8575810c268104b9ae77e86af778c5820a7b63ef6d1", REHOMED),
  plugin("opencode.tools.mcp-events", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", HELD),
  plugin("opencode.tools.mcp-resources", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", REHOMED),
  plugin("opencode.tool.question", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.tool.read", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.tool.artifact", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", REHOMED),
  plugin("opencode.tool.automation", "sha256:4d4634a3b5dbd470034b6b99c387b9d5fa810171e871ca04fbde271ab8695f59", HELD),
  plugin("opencode.tool.cancel", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", HELD),
  plugin("opencode.tool.wait", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", HELD),
  plugin("opencode.tool.cd", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", HELD),
  plugin("opencode.tool.machine", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", HELD),
  plugin("opencode.tool.cross-session", "sha256:c0e636afce7bb9821022cfb70cc808864afa2197e93be394dd5c92cd27a51d69", HELD),
  plugin("opencode.tool.session-interrupt", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", HELD),
  plugin("opencode.tool.session-search", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", HELD),
  plugin("opencode.tool.shell", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.tool.skill", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.tool.subagent", "sha256:c0e636afce7bb9821022cfb70cc808864afa2197e93be394dd5c92cd27a51d69", ENGINE),
  plugin("opencode.tool.codemode-agents", "sha256:a5e47bfbef23c69d5efc9c5cde48adf26271a6a8cd46bb5adfa62e78e4608f22", HELD),
  plugin("opencode.tool.todo", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.tool.webfetch", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.tool.websearch", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.tool.write", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.warming", "sha256:d02bf4f56d5be057cb4a1e13b8c8393b223ea8564ca392b2f3ecf9f944284bd3", ENGINE),
  plugin("opencode.config.instruction", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.config.reference", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.config.agent", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.browser", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.config.command", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.config.compaction", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.config.formatter", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.config.image", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.config.location-watcher", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.config.shell", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.config.session-search", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", HELD),
  plugin("opencode.config.snapshot", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.config.tool-output", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.config.compatibility", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", retire("Inherited .claude / .agents skills are not loaded (ADR-047 N3); explicit import only.")),
  plugin("opencode.config.skill", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.mcp.skill", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", retire("A hosted engine offers a server's skills only with its approved launch (#1885); the plugin is excluded before the generation is built.")),
  plugin("opencode.config.identity", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", HELD),
  plugin("opencode.config.provider", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.provider.discovery", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.dynamic", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.config.websearch", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.config.policy", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  skill("skill://opencode/SKILL.md", "sha256:edad9ae91a6b37985d10b769f2f13bf96db2f0389567642d2161b70bfbdb78db", absorb("customize-codepuppy")),
  skill("skill://report/SKILL.md", "sha256:34779c6d430e67f655d92a0a5245452c799163fc135d1e420ee2bba37f882928", absorb("codepuppy-diagnostics")),
  skill("skill://browser/SKILL.md", "sha256:398ca3dd6559092c07e7d1236216d4586d7a83613a3c721359063ef75b347557", retire("Ships with the upstream browser plugin, which Code Puppy does not load.")),
  skill("skill://codemode-agents/SKILL.md", "sha256:6e24931a1d10d63ab75a1e613fa0499f2559872482ad504487c27a152cb11df8", HELD),
  toolNamespace("<default>", "sha256:96d2cef62cf67e2a62eb190dde6e78c30bc55b0c2c3bdbff78f12461998cc4ea", ENGINE),
  toolNamespace("opencode.session", "sha256:a262ae70d11211f03a9d4b55321161cecd557ec2f8012bb7e893082d7090e614", REHOMED),
  toolNamespace("opencode", "sha256:45527bc078c62ff355cbfa97bfceb4ece81eb2323d381da7fbc6b6c531d5d29f", REHOMED),
  toolNamespace("automation", "sha256:a12a86a055e736d3c98ea1f661caed573b1432332437f4596eae63d4dbab501a", retire("Registered by opencode.tool.automation, which Code Puppy does not load: Code Puppy's own scheduler is the only one (ADR-022).")),
  toolNamespace("browser.tabs", "sha256:b74ea63019ff087b6871635f41b26d8ef67d7eb94985b2a14d980ff8a5d15c98", retire("Registered by the upstream browser plugin, which Code Puppy does not load.")),
  toolNamespace("browser", "sha256:49c9edc2192500b5e68153a2386eb32bac06b043631c24abee72d17ede36bda8", retire("Registered by the upstream browser plugin, which Code Puppy does not load.")),
  toolNamespace("browser.files", "sha256:3045940a5c92f13dde44000515ef5d057e554bff498786bd3669e717bb9b0989", retire("Registered by the upstream browser plugin, which Code Puppy does not load.")),
  toolNamespace("browser.network", "sha256:37fa1ec1849419c36f50980e57c378693c7d49074f0af2c9a7a5f332a4128fc0", retire("Registered by the upstream browser plugin, which Code Puppy does not load.")),
  toolNamespace("browser.trace", "sha256:d88b8889a544cb5b9a60d2a93190b36276182b36e74212eaebb821d97156471f", retire("Registered by the upstream browser plugin, which Code Puppy does not load.")),
  toolNamespace("browser.cpu", "sha256:834d2c842d7ee5aac04093249239d706631bfc2ecbbff0dc69619016a9ed827d", retire("Registered by the upstream browser plugin, which Code Puppy does not load.")),
  toolNamespace("browser.heap", "sha256:6161cf8b3796a1bffa4bf4688fe8f746523ec6b1640070b7e45c680fdc2588ee", retire("Registered by the upstream browser plugin, which Code Puppy does not load.")),
  toolNamespace("machine", "sha256:0c3f7dd4fb0f91c4187709cf0153e1a61836deee451df8e9ed4590d57455fee2", HELD),
];

export const UNCLASSIFIED_UPSTREAM_CAPABILITY = "unclassified upstream capability"
export type UpstreamPerceptionDelta = { readonly reason: "missing" | "new" | "changed"; readonly capability: UpstreamCapability }

const key = (capability: UpstreamCapability) => `${capability.kind}\0${capability.id}`

/** Whole-set equality with the ledger: every actual capability has its row with the same digest, and every row is present. */
export function classifyUpstreamCapabilities(
  actual: readonly UpstreamCapability[],
  ledger: readonly UpstreamPerceptionDisposition[] = UPSTREAM_PERCEPTION_DISPOSITIONS,
): { readonly ok: true } | { readonly ok: false; readonly error: typeof UNCLASSIFIED_UPSTREAM_CAPABILITY; readonly deltas: readonly UpstreamPerceptionDelta[] } {
  const rows = new Map(ledger.map((row) => [key(row.capability), row.capability]))
  const seen = new Set<string>()
  const deltas: UpstreamPerceptionDelta[] = []
  for (const capability of actual) {
    const row = rows.get(key(capability))
    seen.add(key(capability))
    if (!row) deltas.push({ reason: "new", capability })
    else if (row.surfaceDigest !== capability.surfaceDigest) deltas.push({ reason: "changed", capability })
  }
  for (const [id, capability] of rows) if (!seen.has(id)) deltas.push({ reason: "missing", capability })
  return deltas.length ? { ok: false, error: UNCLASSIFIED_UPSTREAM_CAPABILITY, deltas } : { ok: true }
}

/** Tool namespaces whose tools the extension moves under `codepuppy` (upstream-rehome.ts, identity.ts). */
export const REHOMED_TOOL_NAMESPACES: readonly string[] = UPSTREAM_PERCEPTION_DISPOSITIONS
  .filter((row) => row.capability.kind === "tool-namespace" && row.disposition.kind === "rehome-to-codepuppy-tool")
  .map((row) => row.capability.id)
