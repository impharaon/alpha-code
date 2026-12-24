// 设置 · 模型与服务商(spec BR-07 / AC-11,样张 #settings-models-byok)。
// 自带密钥:只列已经接上的服务商(目录里的与用户自己接入的),一行一张状态 —— 可用与延迟,或失败原因与「更新密钥」;
// 「添加服务商」在一个对话框里选目录里的服务商(只填密钥)或接入其它服务(OpenAI / Anthropic 兼容),保存前可以先测。
// 平台模型以表格对比上下文、单次输出、识图与价格倍率。密钥只经 main 保存与测试,界面不回显明文。
// 对话里的快速选模型不经这里,原样可用。
import "./models.css"
import { For, Show, createEffect, createMemo, createResource, createSignal, on, onCleanup } from "solid-js"
import {
  AsyncBoundary,
  Badge,
  Button,
  DataTable,
  Dialog,
  DropdownMenu,
  Icon,
  InlineNotice,
  Input,
  ProviderMark,
  SearchInput,
  Select,
  SettingGroup,
  SettingRow,
  StatusIndicator,
  settle,
  toast,
  type DataColumn,
  type SelectOption,
} from "../../design-system"
import {
  modelsService,
  type ByokProvider,
  type CustomProviderSummary,
  type EffectiveCatalog,
  type PlatformModel,
  type ProviderKeyState,
  type ProviderKeyStatus,
} from "../../services/models"
import { byokEngineId } from "../../../../../ext/host/shared/codepuppy-model-types"
import { settingsStore, type SettingsStore } from "../settings"
import { keySourceText, multiplierText, windowText } from "./models-format"

type MatrixRow = { id: string; name: string; brand: string; context: number; output: number; vision: boolean; price: string; priceValue: number; basis: boolean }
type TestOutcome = { ok: true; ms: number } | { ok: false; reason: string }

/** 「自带密钥」里的一行:目录里的服务商,或用户自己接入的服务。 */
type ProviderRow =
  | { kind: "catalog"; id: string; name: string; provider: ByokProvider; state: ProviderKeyState }
  | { kind: "custom"; id: string; name: string; custom: CustomProviderSummary; state: ProviderKeyState | undefined }

const CUSTOM = "custom" as const
const hostOf = (url: string) => {
  try {
    return new URL(url).host
  } catch {
    return url
  }
}
const slug = (name: string) =>
  name
    .toLowerCase()
    .replace(/[^a-z0-9._-]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 60) || "custom"

/**
 * 新接入的服务取一个没人用过的 id:密钥与定义都按 id 存,撞上已有的那一家就会把它整个换掉(中文名都落到 custom)。
 * 已有的自定义服务、目录里的服务商(及其引擎侧 `<id>-byok`)都算占用;撞了就接 -2、-3……
 */
function newProviderId(name: string, taken: ReadonlySet<string>): string {
  const base = slug(name)
  let id = base
  for (let n = 2; taken.has(id); n++) id = `${base}-${n}`
  return id
}

function TestResult(props: { outcome: TestOutcome | undefined }) {
  return (
    <Show when={props.outcome}>
      {(outcome) => (
        <InlineNotice tone={outcome().ok ? "success" : "error"}>
          {(() => {
            const value = outcome()
            return value.ok ? `连通,${value.ms} 毫秒` : `连不上:${value.reason}`
          })()}
        </InlineNotice>
      )}
    </Show>
  )
}

/**
 * 添加服务商 / 更新密钥。`initial` 给了 = 从某一行进来(只换那一家的密钥);没给 = 先选服务商。
 * 换服务商时密钥与测试结果清空 —— 上一家的密钥不会被拿去测或存到下一家。
 */
function ProviderDialog(props: { initial?: string; catalog: EffectiveCatalog; customs: readonly CustomProviderSummary[]; onClose: () => void; onSaved: (id: string) => void }) {
  /** 从「自己接入的服务」那一行进来:定义照旧,只换密钥(只写密钥,定义里识图等声明原样保留)。 */
  const existing = props.customs.find((entry) => entry.id === props.initial)
  const [choice, setChoice] = createSignal<string>(existing ? CUSTOM : (props.initial ?? props.catalog.byokProviders[0]?.id ?? CUSTOM))
  const [key, setKey] = createSignal("")
  const [name, setName] = createSignal(existing?.name ?? "")
  const [compat, setCompat] = createSignal<"openai" | "anthropic">(existing?.compat ?? "openai")
  const [baseURL, setBaseURL] = createSignal(existing?.baseURL ?? "")
  const [model, setModel] = createSignal(existing?.models.join(", ") ?? "")
  const [testing, setTesting] = createSignal(false)
  const [saving, setSaving] = createSignal(false)
  const [outcome, setOutcome] = createSignal<TestOutcome>()
  createEffect(
    on(choice, () => {
      setKey("")
      setOutcome(undefined)
    }, { defer: true }),
  )
  const provider = () => props.catalog.byokProviders.find((entry) => entry.id === choice())
  const custom = () => choice() === CUSTOM
  const models = () =>
    model()
      .split(/[,，\s]+/)
      .map((entry) => entry.trim())
      .filter(Boolean)
  const missing = () => {
    if (custom()) {
      if (!name().trim()) return "先填写名称"
      if (!baseURL().trim()) return "先填写地址"
      if (models().length === 0) return "先填写模型名"
    }
    return key() ? undefined : "先填写密钥"
  }
  const probe = () => {
    const chosen = provider()
    return chosen
      ? { compat: chosen.compat, baseURL: chosen.baseURL, apiKey: key(), model: chosen.models[0] ?? "" }
      : { compat: compat(), baseURL: baseURL().trim(), apiKey: key(), model: models()[0] ?? "" }
  }
  const test = async () => {
    setTesting(true)
    setOutcome(await modelsService.test(probe()))
    setTesting(false)
  }
  const save = async () => {
    setSaving(true)
    const chosen = provider()
    const keyOnly = chosen?.id ?? existing?.id
    const taken = new Set([...props.customs.map((entry) => entry.id), ...props.catalog.byokProviders.flatMap((entry) => [entry.id, `${entry.id}-byok`])])
    const id = keyOnly ?? newProviderId(name(), taken)
    const result = keyOnly
      ? await modelsService.setKey(keyOnly, key())
      : await modelsService.add({ id, name: name().trim(), compat: compat(), baseURL: baseURL().trim(), apiKey: key(), models: models() })
    setSaving(false)
    if (!result.ok) return toast.error(keyOnly ? "没能保存密钥" : "没能添加服务", result.reason)
    toast.success(chosen ? `${chosen.name} 的密钥已保存` : existing ? `${existing.name} 的密钥已保存` : `已添加 ${name().trim()}`)
    props.onSaved(id)
    props.onClose()
  }
  const blocked = () => (missing() ? { message: missing()! } : undefined)
  return (
    <Dialog
      open
      onOpenChange={(open) => !open && props.onClose()}
      title={props.initial ? `${provider()?.name ?? name()} 密钥` : "添加服务商"}
      footer={
        <>
          <Button variant="secondary" loading={testing()} disabledReason={blocked()} onClick={() => void test()}>
            测试
          </Button>
          <Button variant="primary" loading={saving()} disabledReason={blocked()} onClick={() => void save()}>
            保存
          </Button>
        </>
      }
    >
      <div class="ui-form labels-aside cp-models__form">
        <Show when={!props.initial}>
          <Select
            label="服务商"
            value={choice()}
            options={[...props.catalog.byokProviders.map((entry) => ({ value: entry.id, label: entry.name })), { value: CUSTOM, label: "其它服务(OpenAI / Anthropic 兼容)" }]}
            onChange={setChoice}
          />
        </Show>
        <Show when={custom() && !existing}>
          <Input label="名称" value={name()} onChange={setName} placeholder="例如:公司内网网关" />
          <Select
            label="接口类型"
            value={compat()}
            options={[
              { value: "openai", label: "OpenAI 兼容" },
              { value: "anthropic", label: "Anthropic 兼容" },
            ]}
            onChange={setCompat}
          />
          <Input label="地址" type="url" value={baseURL()} onChange={setBaseURL} placeholder="https://llm.example.com/v1" />
          <Input label="模型" value={model()} onChange={setModel} placeholder="多个用逗号隔开" />
        </Show>
        <Input label="密钥" type="password" value={key()} onChange={setKey} placeholder="粘贴服务商给你的密钥" />
      </div>
      <TestResult outcome={outcome()} />
    </Dialog>
  )
}

/**
 * 新对话默认模型(样张 #settings-models-byok):平台模型 + 已接上的自带密钥服务的模型;「自动」= 平台推荐的默认。
 * 值是 `服务商 id/模型 id`(与对话里选模型同一个引用),存进设置 `models.newChat`,新对话打开时优先用它。
 */
/** 「自动」在选择框里的值(设置里存空串);真实的模型引用总带 `/`,不会撞上。 */
const AUTO_MODEL = "auto"

function DefaultModelRow(props: { settings: SettingsStore; catalog: EffectiveCatalog; rows: readonly ProviderRow[] }) {
  const row = () => props.settings.row("models.newChat")
  const current = () => props.settings.value()?.models.newChat || AUTO_MODEL
  const listed = createMemo((): SelectOption<string>[] => {
    const platform = props.catalog.platformModels.map((model): SelectOption<string> => ({ value: `${props.catalog.platformProvider.id}/${model.id}`, label: model.name, brand: model.brand }))
    const own = props.rows.flatMap((entry): SelectOption<string>[] =>
      entry.kind === "catalog"
        ? entry.provider.models.map((model) => ({ value: `${byokEngineId(entry.provider.id)}/${model}`, label: entry.provider.modelMeta?.[model]?.name ?? model, meta: entry.name, brand: entry.provider.brand }))
        : entry.custom.models.map((model) => ({ value: `${entry.custom.id}/${model}`, label: model, meta: entry.name, icon: "server" as const })),
    )
    return [{ value: AUTO_MODEL, label: "自动" }, ...platform, ...own]
  })
  // 设过的模型不在清单里了(服务移除、目录下架):照样显示它的名字,不悄悄换成别的。
  const missing = createMemo(() => {
    const stored = current()
    return listed().some((option) => option.value === stored) ? undefined : stored
  })
  const options = createMemo((): SelectOption<string>[] => {
    const stored = missing()
    return stored ? [...listed(), { value: stored, label: stored.slice(stored.indexOf("/") + 1) }] : listed()
  })
  return (
    <SettingRow
      title="新对话默认模型"
      status={row().status}
      error={row().error}
      onRetry={() => props.settings.retry("models.newChat")}
      control={
        <Select
          label="新对话默认模型"
          hideLabel
          value={current()}
          options={options()}
          disabled={!props.settings.value()}
          onChange={(next) => next !== current() && void props.settings.commit("models.newChat", (value) => ({ ...value, models: { ...value.models, newChat: next === AUTO_MODEL ? "" : next } }))}
        />
      }
    />
  )
}

export function ModelsProvidersPage(props: { settings?: SettingsStore } = {}) {
  const settings = props.settings ?? settingsStore()
  if (settings.phase() !== "ready" && !settings.value()) void settings.load()
  const [catalog, { refetch: refetchCatalog }] = createResource(() => modelsService.catalog())
  const [keys, { refetch: refetchKeys }] = createResource(() => modelsService.keyStatus())
  const [customs, { refetch: refetchCustoms }] = createResource(() => modelsService.listCustom().catch(() => [] as CustomProviderSummary[]))
  onCleanup(modelsService.onCatalogChange(() => void refetchCatalog()))
  /** 对话框:undefined = 关;"" = 添加服务商;其余 = 那一家的「更新密钥」。 */
  const [dialog, setDialog] = createSignal<string>()
  const [query, setQuery] = createSignal("")
  const [tests, setTests] = createSignal<Readonly<Record<string, TestOutcome | "testing">>>({})
  /** 每家服务商测试的代数:存了新密钥或移除后加一,之前发出、晚到的测试结果作废(#2000 复审 R2)。 */
  const testGeneration = new Map<string, number>()
  const nextTestGeneration = (id: string) => {
    const next = (testGeneration.get(id) ?? 0) + 1
    testGeneration.set(id, next)
    return next
  }
  /** 作废这家之前所有的测试并清掉显示的结果。 */
  const forgetTests = (id: string) => {
    nextTestGeneration(id)
    setTests(({ [id]: _stale, ...rest }) => rest)
  }
  const refresh = () => {
    void refetchKeys()
    void refetchCustoms()
  }

  const rows = createMemo((): ProviderRow[] => {
    const value = catalog()
    const status: ProviderKeyStatus = keys() ?? {}
    if (!value) return []
    const fromCatalog = value.byokProviders.flatMap((provider): ProviderRow[] => {
      const state = status[provider.id]
      return state && state.source !== "none" ? [{ kind: "catalog", id: provider.id, name: provider.name, provider, state }] : []
    })
    const fromUser = (customs() ?? []).map((custom): ProviderRow => ({ kind: "custom", id: custom.id, name: custom.name, custom, state: status[custom.id] }))
    return [...fromCatalog, ...fromUser]
  })

  const test = async (row: ProviderRow) => {
    const generation = nextTestGeneration(row.id)
    setTests((current) => ({ ...current, [row.id]: "testing" }))
    const model = row.kind === "catalog" ? (row.provider.models[0] ?? "") : (row.custom.models[0] ?? "")
    const outcome = await modelsService.testSaved(row.id, model).catch((): TestOutcome => ({ ok: false, reason: "测试没有完成" }))
    if (testGeneration.get(row.id) !== generation) return
    setTests((current) => ({ ...current, [row.id]: outcome }))
  }
  const remove = async (row: ProviderRow) => {
    const result = row.kind === "catalog" ? await modelsService.removeKey(row.id) : await modelsService.remove(row.id)
    if (!result.ok) return toast.error(row.kind === "catalog" ? "没能移除密钥" : "没能移除服务", result.reason)
    forgetTests(row.id)
    refresh()
  }

  const matrix = createMemo((): MatrixRow[] => {
    const value = catalog()
    if (!value) return []
    const needle = query().trim().toLowerCase()
    return value.platformModels
      .filter((model: PlatformModel) => !needle || model.name.toLowerCase().includes(needle) || model.id.toLowerCase().includes(needle))
      .map((model) => ({
        id: model.id,
        name: model.name,
        brand: model.brand,
        context: model.limit.context,
        output: model.limit.output,
        vision: model.imageInput,
        price: multiplierText(model),
        priceValue: model.pricing?.input ?? Number.POSITIVE_INFINITY,
        basis: model.id === value.pricingBasisModelId,
      }))
  })
  const columns = (value: EffectiveCatalog): DataColumn<MatrixRow>[] => {
    // 价格倍率有输入、输出两档时表头说清楚顺序;一个模型都不识图时识图这一列整列不显示。
    const split = value.platformModels.some((model) => model.pricing && model.pricing.input !== model.pricing.output)
    const vision = value.platformModels.some((model) => model.imageInput)
    return [
      {
        key: "name",
        label: "模型",
        sortable: true,
        render: (row) => (
          <span class="cp-models__name">
            <ProviderMark id={row.brand} />
            {row.name}
            {row.basis ? <Badge tone="outline">基准</Badge> : null}
          </span>
        ),
      },
      { key: "context", label: "上下文", align: "right", sortable: true, render: (row) => <span class="cp-num">{windowText(row.context)}</span> },
      { key: "output", label: "单次输出", align: "right", sortable: true, render: (row) => <span class="cp-num">{windowText(row.output)}</span> },
      ...(vision
        ? [{ key: "vision" as const, label: "识图", align: "center" as const, render: (row: MatrixRow) => (row.vision ? <Icon name="check" size={14} label="支持识图" /> : <span class="cp-dim">—</span>) }]
        : []),
      { key: "priceValue", label: split ? "价格(输入 / 输出)" : "价格", align: "right", sortable: true, render: (row) => <span class="cp-num">{row.price}</span> },
    ]
  }

  const ProviderLine = (line: { row: ProviderRow }) => {
    const outcome = () => tests()[line.row.id]
    const failed = () => {
      const value = outcome()
      return value && value !== "testing" && !value.ok ? value : undefined
    }
    const needsKey = () => {
      const state = line.row.state
      return !state || state.source === "needs-reentry" || !state.configured
    }
    const statusText = () => {
      if (needsKey()) return "密钥需要重新输入"
      if (failed()) return "连不上"
      const value = outcome()
      return value && value !== "testing" && value.ok ? `可用 · ${value.ms} 毫秒` : "可用"
    }
    const detail = () => {
      const fail = failed()
      if (fail) return fail.reason
      if (line.row.kind === "custom") return hostOf(line.row.custom.baseURL)
      return keySourceText(line.row.state)
    }
    const alert = () => needsKey() || Boolean(failed())
    return (
      <div data-provider-row={line.row.id}>
        <SettingRow
          alert={alert()}
          lead={
            <span class={line.row.kind === "custom" ? "ui-logo sm quiet" : "ui-logo sm"}>
              {line.row.kind === "catalog" ? <ProviderMark id={line.row.provider.brand} /> : <Icon name="server" size={14} />}
            </span>
          }
          title={line.row.name}
          badge={<StatusIndicator status={alert() ? "error" : "success"} label={statusText()} variant="pill" />}
          description={<span class={!alert() && line.row.kind === "catalog" && line.row.state.hint ? "mono" : undefined}>{detail()}</span>}
          control={
            <>
              <Show
                when={!alert()}
                fallback={
                  <Button variant="secondary" size="sm" icon="key" onClick={() => setDialog(line.row.id)}>
                    更新密钥
                  </Button>
                }
              >
                <Button variant="ghost" size="sm" icon="refresh" loading={outcome() === "testing"} onClick={() => void test(line.row)}>
                  测试
                </Button>
              </Show>
              <DropdownMenu
                label={`${line.row.name} 更多操作`}
                trigger={<Icon name="more" size={16} />}
                entries={[
                  ...(line.row.kind === "catalog" ? [{ label: "更新密钥", icon: "key" as const, onSelect: () => setDialog(line.row.id) }] : []),
                  { label: line.row.kind === "catalog" ? "移除密钥" : "移除", icon: "trash" as const, danger: true, onSelect: () => void remove(line.row) },
                ]}
              />
            </>
          }
        />
      </div>
    )
  }

  return (
    <AsyncBoundary state={catalog.loading && !catalog() ? { phase: "loading" } : settle<EffectiveCatalog>(catalog())}>
      {(value: EffectiveCatalog) => (
        <>
          <SettingGroup>
            <DefaultModelRow settings={settings} catalog={value} rows={rows()} />
          </SettingGroup>
          <SettingGroup
            title="自带密钥"
            actions={
              <Button variant="ghost" size="xs" icon="plus" onClick={() => setDialog("")}>
                添加服务商
              </Button>
            }
          >
            <For each={rows()} fallback={<SettingRow title="还没有接入自己的服务商" description="添加后,对话里就能选它的模型" />}>
              {(row) => <ProviderLine row={row} />}
            </For>
          </SettingGroup>
          <SettingGroup title="平台模型" body="bare" actions={<SearchInput class="cp-models__search" label="搜索模型" placeholder="搜索模型" value={query()} onChange={setQuery} />}>
            <Show when={value.pricingBasisModelId === null}>
              <InlineNotice tone="warning">暂时拿不到平台价格,价格列不显示</InlineNotice>
            </Show>
            <DataTable label="平台模型" columns={columns(value)} rows={matrix()} rowKey={(row) => row.id} dense />
          </SettingGroup>
          <Show when={dialog() !== undefined}>
            <ProviderDialog
              initial={dialog() || undefined}
              catalog={value}
              customs={customs() ?? []}
              onClose={() => setDialog(undefined)}
              onSaved={(id) => {
                // 存了新密钥,之前的测试(含还在路上的)都不再算数:状态回到可用,「测试」按钮回来。
                forgetTests(id)
                refresh()
              }}
            />
          </Show>
        </>
      )}
    </AsyncBoundary>
  )
}
