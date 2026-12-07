/**
 * DESIGN-desktop-sole-authority-and-ux §4.1.4 (#1994): every upstream capability that can reach the model or the user,
 * each with what Code Puppy does with it. One closed set, one row per ID and surface digest — no wildcard or default row.
 * `classifyUpstreamCapabilities` passes only when the engine's actual inventory equals this set row for row; a missing,
 * new, renamed or changed capability is an `unclassified upstream capability` until someone decides its disposition.
 *
 * Main owns this ledger; `@codepuppy/ext` reads the rehomed tool namespaces from it (`upstream-rehome.ts`, identity).
 * The digests are produced by `upstream-perception-dispositions.test.ts`, which activates every internal plugin of the
 * real engine (before the hosted Console exclusion) with every feature flag on — so a flag-gated surface (schedules,
 * artifacts, todo) is pinned as it reads when enabled — and hashes, after normalising the project and home paths:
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
  plugin("opencode.agent", "sha256:e9c543f47d3fdf54d40c53d52930711fcc6922f5bf191e8bc9485d1488e6af2a", ENGINE),
  plugin("opencode.plan", "sha256:b7609143d91eea326e119d7af1bf51e639fb5c79c9d0655d86c4826743e13a48", ENGINE),
  plugin("opencode.command", "sha256:8764518ab1b6ca3ada61eac927b0e272ed1e5d479ae155e7b9802f48cdfc1fbe", ENGINE),
  plugin("opencode.goal", "sha256:0cabe0b13fcfa8e109835e5f2906102f5d560352a004b0d34cf94810e461dbb2", ENGINE),
  plugin("opencode.skill", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", retire("Its two skills are distilled into Code Puppy skills (customize-codepuppy, codepuppy-diagnostics); the plugin is removed.")),
  plugin("opencode.vcs.hg", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.models.dev", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.amazon.bedrock", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.azure", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.cerebras", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.chatgpt", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.cloudflare.ai.gateway", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.cloudflare.workers.ai", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.databricks", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.digitalocean", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.github.copilot", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.gitlab", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.google.vertex", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.kilo", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.llmgateway", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.lmstudio", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.modal", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.neon", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.nvidia", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.ollama", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.opencode", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", retire("OpenCode Console is excluded before the generation is built (ADR-053); models come from Code Puppy's catalog.")),
  plugin("opencode.provider.snowflake.cortex", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.openai", "sha256:c0e636afce7bb9821022cfb70cc808864afa2197e93be394dd5c92cd27a51d69", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.openai-context-caps", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.openrouter", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.poe", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.prompt-cache-key", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.sap.ai.core", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.vllm", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.xai", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.zenmux", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.provider.claude-agent", "sha256:f69b4304863d69edccd98b76f9df405c8a7dbfd741b300d149cf325be5719368", PROVIDER_OR_UPSTREAM_SHELL),
  plugin("opencode.websearch.exa", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.websearch.firecrawl", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.websearch.parallel", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.websearch.tavily", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.websearch.tinyfish", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.tool.patch", "sha256:c0e636afce7bb9821022cfb70cc808864afa2197e93be394dd5c92cd27a51d69", ENGINE),
  plugin("opencode.prompt.openai", "sha256:4a2d4ed46a05bd099e8802b705728bdda7b4e6445c754ebdc0b6984b321347d3", ENGINE),
  plugin("opencode.prompt.anthropic", "sha256:1def42eb5059e779b52031d5a96a4a96915ad5af28b5d29b738f1bddad6ef72c", ENGINE),
  plugin("opencode.prompt.kimi", "sha256:e74f41079a17122ffd02303ccf1dccf67249d6198a83605019d896561a8ac56b", ENGINE),
  plugin("opencode.prompt.arcee", "sha256:a222a6b30a90b17de9cddb07fc0db94b0bbdc09001ac399248a34cafee83df30", ENGINE),
  plugin("opencode.prompt.meta", "sha256:3c53a31362ecc9766c9944842a0c7932b9884b0b1bd95b2ce12d29fafe986af1", ENGINE),
  plugin("opencode.prompt.verbosity", "sha256:c0e636afce7bb9821022cfb70cc808864afa2197e93be394dd5c92cd27a51d69", ENGINE),
  plugin("opencode.prompt.identity", "sha256:c83d7e8815447e6114bf74cdb444b5696990762922a54068fc9dc745b112b3ad", ENGINE),
  plugin("opencode.tool.edit", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.tool.glob", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.tool.grep", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.tool.image-generate", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.tools", "sha256:71dc3dd0523cd6b085f9c64c0e96fc6608a918eab6a682bf9204964a814b0406", REHOMED),
  plugin("opencode.tools.mcp-resources", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", REHOMED),
  plugin("opencode.tool.question", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.tool.read", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.tool.artifact", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", REHOMED),
  plugin("opencode.tool.schedule", "sha256:95225fcc3a5a599e47a2a8b82fd236a05cbbaac3c422f8135c7b3932aebdedf4", REHOMED),
  plugin("opencode.tool.shell", "sha256:c0e636afce7bb9821022cfb70cc808864afa2197e93be394dd5c92cd27a51d69", ENGINE),
  plugin("opencode.tool.skill", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.tool.subagent", "sha256:c0e636afce7bb9821022cfb70cc808864afa2197e93be394dd5c92cd27a51d69", ENGINE),
  plugin("opencode.tool.todo", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.tool.webfetch", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.tool.websearch", "sha256:c0e636afce7bb9821022cfb70cc808864afa2197e93be394dd5c92cd27a51d69", ENGINE),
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
  plugin("opencode.config.snapshot", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.config.tool-output", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.config.compatibility", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", retire("Inherited .claude / .agents skills are not loaded (ADR-047 N3); explicit import only.")),
  plugin("opencode.config.skill", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.config.provider", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.provider.dynamic", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.config.websearch", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  plugin("opencode.config.policy", "sha256:453e9d356f1b1f4d17ba16f75b92c62f36617a977b70c1470feab541b96c3c0a", ENGINE),
  skill("skill://opencode/SKILL.md", "sha256:9c93232873121d9354990566e64d081c667800f08749d965f59fcd6b97d5ef80", absorb("customize-codepuppy")),
  skill("skill://report/SKILL.md", "sha256:f51607728fd369d56f3b1d976d7327ddd95f0745a6902b57e052034030adbdeb", absorb("codepuppy-diagnostics")),
  skill("skill://browser/SKILL.md", "sha256:c233ef31307b98d9ddbd32fac723e16f358c53e7d1beff2c16e7f1af1565a0c5", retire("Ships with the upstream browser plugin, which Code Puppy does not load.")),
  toolNamespace("<default>", "sha256:71bb827fb4dc2539df07588ca543a98e6aa1cf7e1d87999f2fc7cf178827fe93", ENGINE),
  toolNamespace("opencode", "sha256:0df682a5230cb90b2d2469aaa0a257a6877f38a818893a17d1c3f1b7263193ae", REHOMED),
  toolNamespace("browser.tabs", "sha256:c1fc15b83265b5443699854cb43672c68d22743eae74d327cfcc653ba6aa7daf", retire("Registered by the upstream browser plugin, which Code Puppy does not load.")),
  toolNamespace("browser", "sha256:38699b6eb9788d69256f9dd05dd024bac54fc8f3e1bd1ca80a1150fa85ae62df", retire("Registered by the upstream browser plugin, which Code Puppy does not load.")),
  toolNamespace("browser.files", "sha256:57b1088c81ec53376e5d567d53e0f652b2d59bef3b989e2c66e404e4789943d5", retire("Registered by the upstream browser plugin, which Code Puppy does not load.")),
  toolNamespace("browser.network", "sha256:f987a461712dcdcf431a2e354006daa28f5b37357e072f1851e69a2c31d2c368", retire("Registered by the upstream browser plugin, which Code Puppy does not load.")),
  toolNamespace("browser.trace", "sha256:b803dd8f13f843562142387518f81acff0f27405f4861e198ec7a9a93e8ab57b", retire("Registered by the upstream browser plugin, which Code Puppy does not load.")),
  toolNamespace("browser.cpu", "sha256:03ce9fef0b9b32a5bbcfdc38ac50e5d983ead07c6106fe01ccf867235c535124", retire("Registered by the upstream browser plugin, which Code Puppy does not load.")),
  toolNamespace("browser.heap", "sha256:79583c567b530017888ee8f42487fffad70a25aaa93b64626c20cd0c1f97a909", retire("Registered by the upstream browser plugin, which Code Puppy does not load.")),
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
