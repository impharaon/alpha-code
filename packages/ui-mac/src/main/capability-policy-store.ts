// #1994 / DESIGN-desktop-sole-authority-and-ux §4.5.1 —— 目录、命令与能力类「始终允许」的持久规则。
//
// 唯一写者是 main:文件在 `<userData>/state/policy/capability-rules.json`(引擎围栏只读),按 `account × workspaceKey`
// 分区;引擎 SQLite 里不落任何持久放行(I-13)。ext 的 `permission.hook("evaluate")` 只读这份文件,在引擎已判 ask 的请求上
// 按规则放行;设置「工具与网络」经 `toolPolicy` IPC 读写同一份。坏文件不覆盖:读方当作没有规则,写方返回失败。
import { createHash } from "node:crypto"
import fs from "node:fs"
import {
  capabilityRuleKey,
  parseCapabilityRulesDocument,
  type ApprovalScope,
  type CapabilityRule,
  type CapabilityRuleEntry,
  type CapabilityRulesDocument,
} from "../../../ext/host/shared/tool-policy-wire"
import { writeFileAtomicSync } from "../../../ext/host/main/ext-atomic-fs"
import { layoutPaths } from "../../../ext/host/main/user-data-layout"
import { addonCommandText } from "../../../ext/host/shared/extension-runtime-snapshot"

/**
 * 登录账户的策略分区值(REQ-236 `#1575`):「本安装随机标识 + 账户标记」的哈希,不是凭据。两者缺一 = 未登录 / 不给分区,
 * 调用方按 anonymous 处理。sidecar 启动文档的 `policy.account` 与这里写能力规则用的是同一个函数。
 */
export function policyAccountPartition(accountTag: string | undefined, installation: string | undefined): string | undefined {
  return accountTag && installation ? `acct:${createHash("sha256").update(`${installation}:${accountTag}`).digest("hex")}` : undefined
}

export const ANONYMOUS_POLICY_ACCOUNT = "anonymous"

export const capabilityRulesFile = (userDataPath: string) => layoutPaths(userDataPath).policyCapabilityRules

type Loaded = { ok: true; doc: CapabilityRulesDocument } | { ok: false }

function load(file: string): Loaded {
  let text: string
  try {
    text = fs.readFileSync(file, "utf8")
  } catch (error) {
    return (error as NodeJS.ErrnoException)?.code === "ENOENT" ? { ok: true, doc: { version: 1, partitions: {} } } : { ok: false }
  }
  try {
    const doc = parseCapabilityRulesDocument(JSON.parse(text))
    return doc ? { ok: true, doc } : { ok: false }
  } catch {
    return { ok: false }
  }
}

export type CapabilityPolicyStore = ReturnType<typeof createCapabilityPolicyStore>

/**
 * #2000 U-53 / C1 review: a shell grant whose text is an installed connector's declared add-on install command is the 「始终允许」
 * of that one command (the policy saves it word for word, ext policy/index.ts) — it is saved exact, so no later lookup reads its
 * text as a wildcard.
 */
export function declaredAddonRule(declared: readonly (readonly string[])[]): (rule: CapabilityRule) => boolean {
  const texts = new Set(declared.map(addonCommandText))
  return (rule) => rule.action === "shell" && texts.has(rule.resource)
}

export function createCapabilityPolicyStore(deps: { file: string; account: () => string; now?: () => number; exact?: (rule: CapabilityRule) => boolean }) {
  const now = deps.now ?? Date.now
  // 一个文件一条写链:同进程两次写各自读到旧版本时,后写不吞掉先写。
  let chain: Promise<unknown> = Promise.resolve()
  const serial = <T>(run: () => T): Promise<T> => {
    const next = chain.then(run)
    chain = next.catch(() => undefined)
    return next
  }
  const mutate = (scope: ApprovalScope, change: (rules: CapabilityRuleEntry[]) => CapabilityRuleEntry[]) =>
    serial((): { ok: true } | { ok: false; code: "write-failed" } => {
      const loaded = load(deps.file)
      if (!loaded.ok) return { ok: false, code: "write-failed" }
      const account = deps.account()
      const partitions = { ...loaded.doc.partitions, [account]: { ...loaded.doc.partitions[account] } }
      const next = change([...(partitions[account]![scope.workspaceKey] ?? [])])
      if (next.length) partitions[account]![scope.workspaceKey] = next
      else delete partitions[account]![scope.workspaceKey]
      if (!Object.keys(partitions[account]!).length) delete partitions[account]
      try {
        writeFileAtomicSync(deps.file, JSON.stringify({ version: 1, partitions } satisfies CapabilityRulesDocument, null, 2) + "\n", { mode: 0o600 })
        return { ok: true }
      } catch {
        return { ok: false, code: "write-failed" }
      }
    })
  return {
    /** 这一分区的规则;文件坏了返回 undefined(设置页如实显示读不了,不显示成「没有规则」)。 */
    read(scope: ApprovalScope): readonly CapabilityRuleEntry[] | undefined {
      const loaded = load(deps.file)
      return loaded.ok ? (loaded.doc.partitions[deps.account()]?.[scope.workspaceKey] ?? []) : undefined
    },
    add(scope: ApprovalScope, rules: readonly CapabilityRule[]) {
      const at = new Date(now()).toISOString()
      return mutate(scope, (existing) => {
        const keys = new Set(rules.map(capabilityRuleKey))
        return [...existing.filter((rule) => !keys.has(capabilityRuleKey(rule))), ...rules.map(({ match: _match, ...rule }) => ({ ...rule, effect: "allow" as const, ...(deps.exact?.(rule) ? { match: "exact" as const } : {}), at }))]
      })
    },
    remove(scope: ApprovalScope, rule: CapabilityRule) {
      const key = capabilityRuleKey(rule)
      return mutate(scope, (existing) => existing.filter((item) => capabilityRuleKey(item) !== key))
    },
    clear(scope: ApprovalScope) {
      return mutate(scope, () => [])
    },
  }
}
