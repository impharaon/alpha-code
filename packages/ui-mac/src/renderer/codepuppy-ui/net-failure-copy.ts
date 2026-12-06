// `#1572` 联网失败卡在哪一层 → 用户读到的那一句(方案 docs/design/req236-network-diagnosis.md §2.2 文案表)。
// 唯一入口:日程、云任务派发、回合错误卡、工具卡,以及下游的目录状态行与远端 MCP 状态呈现都调它。
// 层由 @opencode/schema/codepuppy-net-failure 给出;这里只选句子,不判层。
// 文案按 owner 规矩:一句状态 + 下一步,不解释原因、不加括号;技术原文留在原处(开发者详情 / 错误码)。

import type { NetFailureLayer } from "@opencode/schema/codepuppy-net-failure"
import { egressPolicyDenialOf, type EgressDenialDetail } from "../../shared/egress-denial"
import { t } from "../i18n"

const COPY: Record<NetFailureLayer, Parameters<typeof t>[0]> = {
  policy: "codepuppy.net.policy",
  dns: "codepuppy.net.dns",
  tcp: "codepuppy.net.tcp",
  "connect-timeout": "codepuppy.net.connectTimeout",
  "tls-silent": "codepuppy.net.tlsSilent",
  "tls-failed": "codepuppy.net.tlsFailed",
  "tls-cert": "codepuppy.net.tlsCert",
  http: "codepuppy.net.http",
  timeout: "codepuppy.net.timeout",
}

const BRIEF: Record<NetFailureLayer, Parameters<typeof t>[0]> = {
  policy: "codepuppy.net.brief.policy",
  dns: "codepuppy.net.brief.dns",
  tcp: "codepuppy.net.brief.tcp",
  "connect-timeout": "codepuppy.net.brief.connectTimeout",
  "tls-silent": "codepuppy.net.brief.tlsSilent",
  "tls-failed": "codepuppy.net.brief.tlsFailed",
  "tls-cert": "codepuppy.net.brief.tlsCert",
  http: "codepuppy.net.brief.http",
  timeout: "codepuppy.net.brief.timeout",
}

/** 这一层的短语,放进「正在重试 · 第 N 次」这种一行状态里:不带主机名,也不带下一步(程序正在自己重试)。 */
export function netFailureBrief(layer: NetFailureLayer): string {
  return t(BRIEF[layer])
}

/** 这一层的那句话;没有主机名(或拿不到可信的)时说「对方服务器」。 */
export function netFailureCopy(layer: NetFailureLayer, host?: string): string {
  return t(COPY[layer], { host: host || t("codepuppy.net.hostFallback") })
}

/** 工具失败原文里认出的本机出网拒绝(目的地 + 原因);认不出 ⇒ undefined,卡片保持原样。只读文字,不碰任何判定。 */
export function egressDenialOfFailure(text: string | undefined): { authority: string; detail?: EgressDenialDetail } | undefined {
  const denial = egressPolicyDenialOf(text)
  if (!denial) return undefined
  return denial.detail ? { authority: denial.authority, detail: denial.detail } : { authority: denial.authority }
}

/**
 * 本机出网策略拒绝的那一句(DESIGN-v033-plugins-preview-office §4.2,#1757):按拒绝行里读回的原因分态 ——
 * 你拒绝了 / 不是公网地址 / 等待批准超时 / 批准服务不可用;认不出原因时仍是原来那一句「被本机网络策略拦下」。
 */
export function egressDenialCopy(denial: { authority: string; detail?: EgressDenialDetail }): string {
  if (denial.detail === "user-denied") return t("codepuppy.network.deniedByUser", { site: denial.authority })
  if (denial.detail === "non-public") return t("codepuppy.network.deniedNonPublic", { site: denial.authority })
  if (denial.detail === "approval-timeout") return t("codepuppy.network.approvalTimedOut")
  if (denial.detail === "approval-unavailable") return t("codepuppy.network.approvalUnavailable")
  return t("codepuppy.timeline.turnErrorEgressBlocked", { authority: denial.authority })
}
