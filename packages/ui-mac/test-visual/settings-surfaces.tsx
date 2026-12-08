// 设置页的真浏览器版式场景(#2000)。`?scene=primitives`:设计系统的设置原语(分组卡、留白正文、按钮忙碌、
// 只画进度条的额度表、禁用原因、选择框)按生产组件与生产 CSS 摆在一张设置页宽度里,供 settings-surfaces.browser.test.ts 量布局。
import type { JSX } from "solid-js"
import { render } from "solid-js/web"
import "../src/renderer/design-system/components.css"
import { Button, PageScaffold, QuotaMeter, Select, SettingGroup, SettingRow, StackedMeter, disabledReason } from "../src/renderer/design-system"
import { AccountUsagePage } from "../src/renderer/features/account"
import { ModelsProvidersPage } from "../src/renderer/features/models"
import { createSettingsStore, SettingsPage } from "../src/renderer/features/settings"
import { CODEPUPPY_SETTINGS_DEFAULTS } from "../src/shared/settings-adapters"
import { setLocale } from "../src/renderer/i18n"

setLocale("zh")

const params = new URLSearchParams(location.search)
const scene = params.get("scene") ?? "primitives"

function Primitives() {
  return (
    <div class="ui-root a-ui" style={{ width: "640px", padding: "24px" }} data-scene="primitives">
      <SettingGroup title="第一节">
        <SettingRow title="一行" control={<Button size="sm">按钮</Button>} />
      </SettingGroup>
      <SettingGroup title="第二节" body="padded">
        <div data-padded-child>表单与图表放在留白正文里</div>
      </SettingGroup>
      <SettingGroup>
        <SettingRow title="接续卡" control={<span />} />
      </SettingGroup>
      <SettingGroup title="忙碌按钮">
        <SettingRow
          title="三种按钮"
          control={
            <>
              <Button variant="primary" size="sm" loading data-busy="primary">
                保存
              </Button>
              <Button variant="secondary" size="sm" loading data-busy="secondary">
                安装
              </Button>
              <Button variant="ghost" size="sm" loading data-busy="ghost">
                打开设置
              </Button>
            </>
          }
        />
        <SettingRow
          title="下载进度"
          description={<QuotaMeter variant="track" label="下载进度" used={86} total={212} />}
          control={<Button size="sm" disabledReason={disabledReason("先登录")} data-locked>
            充值
          </Button>}
        />
        {/* 选择框在表单里常被拉宽(两栏表单的整列);撑宽它,量文字靠哪边。 */}
        <style>{"[data-select-host] .ui-select { width: 100%; }"}</style>
        <SettingRow
          title="选择框"
          control={
            <div style={{ width: "220px" }} data-select-host>
              <Select label="选择" hideLabel value="a" options={[{ value: "a", label: "启用" }, { value: "b", label: "跟随整类(当前:询问)" }]} onChange={() => {}} />
            </div>
          }
        />
      </SettingGroup>
      {/* #2000 分段占用条:上下文弹层的竖排图例(数字一列靠右)与本机存储的横排图例(四类一行)。 */}
      <div style={{ width: "320px" }} data-stacked="rows">
        <StackedMeter
          label="上下文占用"
          total={200_000}
          segments={[{ label: "规则与记忆", value: 18_000 }, { label: "技能", value: 4_000 }, { label: "对话", value: 66_000 }]}
          format={(value) => `${(value / 10_000).toFixed(1)} 万`}
          remaining="剩余"
        />
      </div>
      <div style={{ width: "592px" }} data-stacked="columns">
        <StackedMeter
          label="本机存储占用"
          total={8_400}
          segments={[{ label: "会话记录", value: 3_900 }, { label: "扩展与组件", value: 2_600 }, { label: "缓存", value: 1_200 }, { label: "备份", value: 700 }]}
          format={(value) => `${(value / 1000).toFixed(1)} GB`}
          legend="columns"
        />
      </div>
    </div>
  )
}

// ── 工具与网络(#1994 #perm-settings):生产 SettingsPage,清单与写入走桩;`&project=0` = 从首页进(没有打开项目)。──
const BUILTIN = ["read", "write", "edit", "patch", "glob", "grep", "list", "shell", "webfetch", "websearch", "todowrite", "question", "subagent", "skill", "models", "list_mcp_resources", "read_mcp_resource"]
const digest = `sha256:${"a".repeat(64)}`
const builtinTool = (name: string) => ({
  canonical: `builtin::${name}`,
  identity: { source: "builtin", origin: "", name },
  technicalId: name,
  authority: { kind: "not-asserted" },
  bindingDigest: digest,
  effective: { state: "enabled", action: "allow", reason: { kind: "default", class: "builtin" } },
  newlyDiscovered: false,
})
const toolsInventory = (workspace: string) => ({
  version: 1,
  partition: { account: "anonymous", workspace },
  user: { status: "ok" },
  managed: { status: "ok" },
  classRecords: [],
  services: [{ source: "builtin", origin: "", class: "builtin", authority: { kind: "not-asserted" }, bindingDigest: digest, tools: BUILTIN.map(builtinTool) }],
  invalid: { count: 0, entries: [] },
})
const toolPolicyCalls: unknown[] = []
const toolPolicy = {
  inventory: async (input: { directory: string; scope?: { kind: "user" } }) => {
    toolPolicyCalls.push(input)
    return {
      ok: true,
      inventory: toolsInventory(input.scope?.kind === "user" || input.directory.endsWith("Code Puppy") ? "user-global" : "prj_1"),
      capabilities: [{ scope: { kind: "user", workspaceKey: "user-global" }, rules: [{ action: "bash", resource: "git status *", effect: "allow", at: "2026-12-02T08:00:00.000Z" }] }],
    }
  },
  setRecord: async () => ({ ok: true }),
  removeRecord: async () => ({ ok: true }),
  reset: async () => ({ ok: true }),
}
Object.defineProperty(window, "api", { configurable: true, value: { workspaceDefaultDir: async () => "/Users/me/Code Puppy" } })
;(window as unknown as { __toolPolicyCalls: unknown[] }).__toolPolicyCalls = toolPolicyCalls

function ToolsNetwork() {
  let value = structuredClone(CODEPUPPY_SETTINGS_DEFAULTS)
  let revision = 0
  const store = createSettingsStore({
    read: async () => ({ ok: true, value, revision: `s${revision}` }),
    update: async (change) => ((value = change(value)), { value, revision: `s${++revision}` }),
    repair: async () => ({ value, revision: `s${++revision}` }),
    subscribe: () => () => {},
  })
  return (
    <div class="ui-root a-ui" style={{ display: "flex", height: "100vh" }}>
      <main class="main on-subtle" data-scene="tools-network">
        <SettingsPage section="tools-network" directory={params.get("project") === "0" ? undefined : "/Users/me/codepuppy"} store={store} apis={{ toolPolicy: toolPolicy as never }} />
      </main>
    </div>
  )
}

// ── 模型与服务商(V2 #settings-models-byok):生产 ModelsProvidersPage,目录与服务商走桩。──
function Models() {
  const stub = (window as unknown as { api: Record<string, unknown> }).api
  stub.models = {
    catalog: async () => ({
      platformProvider: { id: "codepuppy", name: "Code Puppy", npm: "" },
      pricingBasisModelId: "flash",
      platformModels: [
        { id: "opus", name: "Claude Opus 5.5", brand: "anthropic", pricing: { input: 5, output: 5 }, limit: { context: 1_000_000, output: 128_000 }, imageInput: true },
        { id: "flash", name: "DeepSeek V4 Flash", brand: "deepseek", pricing: { input: 1, output: 1 }, limit: { context: 128_000, output: 32_000 }, imageInput: false },
      ],
      byokProviders: [{ id: "anthropic", name: "Anthropic", brand: "anthropic", compat: "anthropic", baseURL: "https://api.anthropic.com", models: ["claude"] }],
    }),
    subscribeCatalog: () => () => {},
  }
  stub.providers = {
    keyStatus: async () => ({ anthropic: { configured: true, source: "keychain", hint: "3f9a" }, "corp-gw": { configured: false, source: "needs-reentry" } }),
    listCustom: async () => [{ id: "corp-gw", name: "公司内网网关", compat: "openai", baseURL: "https://llm.corp.example/v1", models: ["qwen"] }],
    testSaved: async () => ({ ok: true, ms: 320 }),
    test: async () => ({ ok: true, ms: 320 }),
  }
  return (
    <div class="ui-root a-ui" style={{ display: "flex", height: "100vh" }}>
      <main class="main on-subtle" data-scene="models">
        <PageScaffold title="模型与服务商" variant="centered">
          <ModelsProvidersPage />
        </PageScaffold>
      </main>
    </div>
  )
}

// ── 账户与用量(V2 #settings-account-usage):生产 AccountUsagePage,登录态与账户读走桩;花费大到刻度要写「万」。──
function Account() {
  const stub = (window as unknown as { api: Record<string, unknown> }).api
  const auth = { status: "logged-in", mode: "platform", platformStatus: "ready", identityEpoch: 1, account: {} }
  stub.auth = { getState: async () => auth, subscribe: () => () => {}, start: async () => {} }
  stub.cloud = { openBillingPage: async () => {} }
  const window5h = { usedCredits: 62, limitCredits: 100, resetsInMin: 140 }
  const window7d = { usedCredits: 38, limitCredits: 100, resetsInMin: 5000 }
  const day = (date: string, chat: number, web: number) => ({ date, tokens: 0, spendFen: chat + web, spendBySource: { chat, web } })
  const at = Date.UTC(2026, 11, 4, 2, 21)
  stub.account = {
    summary: async () => ({ balanceFen: 128450, walletUsedFen: 0, plan: { id: "pro", name: "专业版", status: "active", window5h, window7d, renewsAt: "", daysLeft: 20 }, usage: { todayTokens: 0, weekTokens: 0, tasksThisMonth: 0 }, usageSeries: [] }),
    dailyUsage: async () => ({
      days: [day("2026-11-28", 620_000, 12_000), day("2026-11-29", 410_000, 0), day("2026-11-30", 180_000, 0), day("2026-12-01", 1_240_000, 64_000), day("2026-12-02", 890_000, 0), day("2026-12-03", 660_000, 22_000), day("2026-12-04", 510_000, 11_000)],
    }),
    transactions: async () => ({
      transactions: [
        { seq: 4, opId: "o4", kind: "usage_settled", domain: "wallet", amount: -284, createdAt: at, source: "chat" },
        { seq: 3, opId: "o3", kind: "allowance_consumed", domain: "allowance", amount: -1200, createdAt: at - 3_600_000, source: "chat" },
        { seq: 2, opId: "o2", kind: "usage_settled", domain: "wallet", amount: -12, createdAt: at - 7_200_000, source: "web" },
        { seq: 1, opId: "o1", kind: "payment_credited", domain: "wallet", amount: 50_000, createdAt: at - 86_400_000 },
      ],
    }),
  }
  return (
    <div class="ui-root a-ui" style={{ display: "flex", height: "100vh" }}>
      <main class="main on-subtle" data-scene="account">
        <PageScaffold title="账户与用量" variant="centered">
          <AccountUsagePage now={() => Date.UTC(2026, 11, 4, 8)} />
        </PageScaffold>
      </main>
    </div>
  )
}

const SCENES: Record<string, () => JSX.Element> = { primitives: Primitives, "tools-network": ToolsNetwork, models: Models, account: Account }
render(() => (SCENES[scene] ?? (() => <div />))(), document.getElementById("root")!)
;(window as unknown as { __harnessReady: boolean }).__harnessReady = true
