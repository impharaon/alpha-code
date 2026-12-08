import { canonicalJsonBytes, sha256Hex, type PluginPackageV2 } from "@codepuppy/kernel"

/**
 * #2000(审计 R2 #1):目录包的内容摘要。审批卡上「内容 / 需要」读的那份包与最终装进去的那份包据此比对 ——
 * 等审批期间同一 ID 的目录包换了版本(多了技能或密钥),装的就不再是卡上那份。
 */
export const catalogPackageDigest = (manifest: PluginPackageV2) => "sha256:" + sha256Hex(canonicalJsonBytes(manifest))
