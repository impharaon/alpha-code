// 技能详情 / 助手详情(0.3.7 r2 已批样张 `2026-12-10-037-ux-frames/frames.html#hub-skill-detail` / `#hub-agent-detail`):
// 与扩展包详情同一套写法 —— 返回 + EntityDetailHeader(名称、来源、状态、一句用途、元信息行、开关与 ⋯)+ 一排页签。
// 内容只读 main 的 `ext-entity-detail`(包条目读包账本里的指令,本机文件读文件本身;文件头已去掉、密钥只剩占位)。
// 权限列只读(定义在技能 / 助手文件里),与扩展包详情可改的权限下拉同宽 128、同一条右边线。
import { createMemo, createResource, createSignal, For, Show, type JSX } from "solid-js"
import { Button, CatalogCard, DataTable, DirectoryRow, EmptyState, EntityDetailHeader, Icon, StatusIndicator, Switch, Tabs, type DataColumn, type Status, type TabItem } from "../design-system"
import { MarkdownProse } from "../features/preview/markdown-prose"
import { builtinToolTitle } from "../codepuppy-ui/settings-tools"
import { HubIc } from "./ext-presentation"
import { extIpc } from "./ext-ipc"
import type { HubEntityDetailV1, HubEntityRefV1, HubEntityToolRuleV1 } from "../../shared/hub-entity-detail"

const RULE: Record<HubEntityToolRuleV1["rule"], { status: Status; text: string }> = {
  allow: { status: "success", text: "允许" },
  ask: { status: "pending", text: "每次询问" },
  deny: { status: "cancelled", text: "禁止" },
}

/** 只读的权限:定义在技能 / 助手文件里,不能在这里改。宽度与可改的权限下拉相同(128)。 */
export function RuleBadge(props: { rule: HubEntityToolRuleV1["rule"] }) {
  return (
    <span class="ui-rule" data-rule={props.rule}>
      <StatusIndicator status={RULE[props.rule].status} label={RULE[props.rule].text} />
    </span>
  )
}

export function provenanceText(detail: Pick<HubEntityDetailV1, "provenance">, packageName?: string): string {
  const provenance = detail.provenance
  if (provenance.kind === "package") return `来自 ${packageName ?? provenance.packageName}`
  return provenance.kind === "global" ? "本机全局" : provenance.kind === "project" ? "当前项目" : "系统内置"
}

const EFFORT: Record<string, string> = { minimal: "很低", low: "低", medium: "中", high: "高", xhigh: "很高", max: "最高" }
const MEMORY: Record<string, string> = { user: "跨项目共享记忆", project: "项目级独立记忆", local: "仅本机记忆" }

type ToolRow = { key: string; group?: boolean; name: string; id?: string; rule?: HubEntityToolRuleV1["rule"] }

/** 规则 → 表格行:内置工具一组,每个连接器一组(依赖的连接器即使没写规则也成一组);组头不计数。 */
export function entityToolRows(detail: Pick<HubEntityDetailV1, "rules" | "mcpDependencies">, connectorLabel?: (name: string) => string | undefined): { rows: ToolRow[]; count: number } {
  const builtin = detail.rules.filter((rule) => !rule.tool.startsWith("mcp__"))
  const servers = new Map<string, HubEntityToolRuleV1[]>()
  for (const name of detail.mcpDependencies) servers.set(name, [])
  for (const rule of detail.rules) {
    if (!rule.tool.startsWith("mcp__")) continue
    const server = rule.tool.slice(5).split("__")[0] ?? ""
    servers.set(server, [...(servers.get(server) ?? []), rule])
  }
  const rows: ToolRow[] = []
  let count = 0
  const ruleRow = (rule: HubEntityToolRuleV1, index: number, name: string): ToolRow => ({
    key: `${rule.tool}:${rule.pattern ?? ""}:${index}`,
    name,
    id: rule.pattern ? `${rule.tool}(${rule.pattern})` : rule.tool,
    rule: rule.rule,
  })
  if (builtin.length) {
    rows.push({ key: "group:builtin", group: true, name: "内置工具" })
    builtin.forEach((rule, index) => rows.push(ruleRow(rule, index, builtinToolTitle(rule.tool) ?? rule.tool)))
    count += builtin.length
  }
  for (const [server, rules] of servers) {
    rows.push({ key: `group:${server}`, group: true, name: connectorLabel?.(server) ?? server })
    rules.forEach((rule, index) => rows.push(ruleRow(rule, index, rule.tool.split("__").slice(2).join("__") || "全部工具")))
    count += rules.length || 1
  }
  return { rows, count }
}

function bytesText(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 102.4) / 10} KB`
  return `${Math.round(bytes / (1024 * 102.4)) / 10} MB`
}

export function HubEntityDetail(props: {
  target: HubEntityRefV1
  /** 返回链接上的字:频道名,或从扩展包详情点进来时的扩展包名。 */
  crumb: string
  onBack: () => void
  /** 来自扩展包的条目:点来源回到那个扩展包的详情。 */
  onOpenPackage?: () => void
  /** 预载技能的一行:打开那个技能的详情;没有就不可点。 */
  /** 预载技能行:能打开那个技能的详情就给一个打开动作,找不到就不给(行不可点)。 */
  openSkill?: (name: string) => (() => void) | undefined
  /** 扩展包在界面上的名字(与频道卡片、扩展包详情页头同一个);缺席用 main 给的名字。 */
  packageName?: string
  /** 连接器服务名 → 用户认得的名字(状态投影里的展示名)。 */
  connectorLabel?: (name: string) => string | undefined
  /** 启用开关;缺席 = 这个条目在这里没有开关(系统内置等)。 */
  toggle?: { checked: boolean; busy?: boolean; onChange: (checked: boolean) => void }
  menu?: JSX.Element
}) {
  const key = () => JSON.stringify(props.target)
  const [result] = createResource(key, () => extIpc.entityDetail(props.target))
  const detail = () => {
    const value = result()
    return value?.ok ? value.detail : undefined
  }
  const [tab, setTab] = createSignal<string>("body")
  const tools = createMemo(() => {
    const value = detail()
    return value ? entityToolRows(value, props.connectorLabel) : { rows: [], count: 0 }
  })
  const columns: DataColumn<ToolRow>[] = [
    {
      key: "name",
      label: "工具",
      render: (row) =>
        row.group ? (
          <span class="grp-h">{row.name}</span>
        ) : (
          <span class="nm" data-entity-tool={row.id}>
            {row.name}
            <Show when={row.id && row.id !== row.name}>
              <code class="id">{row.id}</code>
            </Show>
          </span>
        ),
    },
    { key: "rule", label: "权限", align: "right", render: (row) => (row.rule ? <RuleBadge rule={row.rule} /> : null) },
  ]
  const body = (value: HubEntityDetailV1) => (
    <div class="codepuppy-entity-prose" data-entity-body={value.kind}>
      <Show
        when={value.body.trim()}
        fallback={<EmptyState icon="file-text" title={value.kind === "agent" ? "这个助手没有写角色设定" : "这个技能没有写指令说明"} />}
      >
        <MarkdownProse text={value.body} path="" read={async () => ({ ok: false, reason: "不读本机图片" })} openLink={(href) => void window.api.openLink(href)} />
      </Show>
    </div>
  )
  const toolTable = () => (
    <div class="package-tools codepuppy-entity-tools" data-entity-tools="">
      <DataTable label="工具" dense rows={tools().rows} rowKey={(row) => row.key} rowClass={(row) => (row.group ? "grp" : undefined)} columns={columns} />
    </div>
  )
  const tabs = createMemo((): TabItem<string>[] => {
    const value = detail()
    if (!value) return []
    const agent = value.kind === "agent"
    const items: TabItem<string>[] = [
      { value: "body", label: agent ? "角色设定" : "指令说明", content: () => body(value) },
      { value: "tools", label: agent ? "工具与权限" : "工具与依赖", count: tools().count, content: toolTable },
    ]
    if (!agent && value.bundledFiles.length)
      items.push({
        value: "files",
        label: "附带文件",
        count: value.bundledFiles.length,
        content: () => (
          <div class="package-tools" data-entity-files="">
            <DataTable
              label="附带文件"
              dense
              rows={value.bundledFiles.map((file) => ({ path: file.path, bytes: file.bytes }))}
              rowKey={(row) => row.path}
              columns={[
                { key: "path", label: "文件", render: (row) => <code class="id">{row.path}</code> },
                { key: "bytes", label: "大小", align: "right", render: (row) => <span class="num">{bytesText(row.bytes)}</span> },
              ]}
            />
          </div>
        ),
      })
    if (agent && value.preloadSkills.length)
      items.push({
        value: "skills",
        label: "预载技能",
        count: value.preloadSkills.length,
        content: () => (
          <div data-entity-skills="">
            <CatalogCard label="预载技能" columns={1}>
              <For each={value.preloadSkills}>
                {(skill) => (
                  <span data-entity-skill={skill.name} data-entity-skill-open={props.openSkill?.(skill.name) ? "" : undefined}>
                    <DirectoryRow
                      name={skill.displayName}
                      description={skill.displayName === skill.name ? undefined : skill.name}
                      lead={<span class="codepuppy-ext-kit-ic"><Icon name="book" size={16} /></span>}
                      onOpen={props.openSkill?.(skill.name)}
                      action={props.openSkill?.(skill.name) ? <Icon name="chevron-right" size={14} /> : undefined}
                    />
                  </span>
                )}
              </For>
            </CatalogCard>
          </div>
        ),
      })
    return items
  })
  const modelText = (value: HubEntityDetailV1) => {
    const model = value.model ? `模型：${value.model}` : "模型：跟随当前对话"
    return value.effort ? `${model}（推理：${EFFORT[value.effort] ?? value.effort}）` : model
  }
  const scopeText = (value: HubEntityDetailV1) =>
    value.provenance.kind === "project" || (value.provenance.kind === "package" && value.provenance.projectPath) ? "生效范围：仅当前项目" : "生效范围：我的所有项目"
  return (
    <div class="codepuppy-ext-detail package-detail codepuppy-entity-detail" data-entity-detail={props.target.kind}>
      <nav class="codepuppy-ext-crumbs">
        <Button variant="ghost" size="sm" class="codepuppy-ext-crumb-link" data-entity-back="" onClick={props.onBack}>
          <HubIc name="left" size={14} />
          {props.crumb}
        </Button>
      </nav>
      <Show
        when={detail()}
        fallback={
          <Show when={result() && !result()!.ok}>
            <EmptyState icon="circle-alert" title={props.target.kind === "agent" ? "读不到这个助手" : "读不到这个技能"} />
          </Show>
        }
      >
        {(value) => (
          <>
            <EntityDetailHeader
              titleRef={(element) => {
                element.tabIndex = -1
                element.dataset.entityHeading = ""
              }}
              title={value().displayName}
              lead={
                <span class="codepuppy-ext-dhead-ic">
                  <Icon name={value().kind === "agent" ? "bot" : "book"} size={20} />
                </span>
              }
              badge={
                <>
                  <span class="ui-badge src" data-entity-provenance={value().provenance.kind}>
                    {provenanceText(value(), props.packageName)}
                  </span>
                  <StatusIndicator status={value().enabled ? "success" : "idle"} label={value().enabled ? "已启用" : "已停用"} variant="pill" />
                </>
              }
              meta={
                <>
                  <Show when={value().shortDescription}>
                    <span class="sum" data-entity-summary="">{value().shortDescription}</span>
                  </Show>
                  <div class="meta">
                    <Show
                      when={value().provenance.kind === "package" && props.onOpenPackage}
                      fallback={<span>来源：{provenanceText(value(), props.packageName).replace(/^来自 /, "扩展包 ")}</span>}
                    >
                      <span>
                        来自扩展包：
                        <Button variant="ghost" size="xs" class="codepuppy-entity-pack-link" data-entity-open-package="" onClick={() => props.onOpenPackage!()}>
                          {props.packageName ?? (value().provenance as { packageName: string }).packageName}
                        </Button>
                      </span>
                    </Show>
                    <Show when={value().kind !== "agent" && value().command}>
                      {(command) => (
                        <span>
                          调用方式：<code class="id">{command()}</code> 或自动调用
                        </span>
                      )}
                    </Show>
                    <Show when={value().kind === "agent"}>
                      <span data-entity-model="">{modelText(value())}</span>
                      <Show when={value().memory}>{(memory) => <span>记忆：{MEMORY[memory()] ?? memory()}</span>}</Show>
                      <Show when={value().maxTurns}>{(turns) => <span>最多 {turns()} 轮</span>}</Show>
                    </Show>
                    <span>{scopeText(value())}</span>
                  </div>
                </>
              }
              actions={
                <>
                  <Show when={props.toggle}>
                    {(toggle) => (
                      <Switch
                        checked={toggle().checked}
                        pending={toggle().busy}
                        disabled={toggle().busy}
                        ariaLabel={`启用 ${value().displayName}`}
                        onChange={(checked) => toggle().onChange(checked)}
                      />
                    )}
                  </Show>
                  {props.menu}
                </>
              }
            />
            <Tabs class="package-tabs" label={`${value().displayName} 内容`} value={tabs().some((item) => item.value === tab()) ? tab() : "body"} onChange={setTab} items={tabs()} />
          </>
        )}
      </Show>
    </div>
  )
}
