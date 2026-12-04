// 设置 · 模型与服务商(spec BR-07 / AC-11,样张 #settings-models-byok)。自带密钥的服务商一行一张状态,密钥在保存前可以先测连通;
// 平台模型以表格对比上下文、单次输出、识图与价格倍率;自定义节点可以直接测连通。密钥只经 main 保存,界面不回显明文。
// 对话里的快速选模型不经这里,原样可用。
import "./models.css"
import { For, Show, createMemo, createResource, createSignal, onCleanup } from "solid-js"
import {
  AsyncBoundary,
  Badge,
  Button,
  DataTable,
  Dialog,
  Icon,
  InlineNotice,
  Input,
  PageScaffold,
  SearchInput,
  Select,
  SettingGroup,
  SettingRow,
  settle,
  toast,
  type DataColumn,
} from "../../design-system"
import { modelsService, type ByokProvider, type EffectiveCatalog, type PlatformModel, type ProviderTestInput } from "../../services/models"
import { keyStateText, multiplierText, windowText } from "./models-format"

type MatrixRow = { id: string; name: string; context: number; output: number; vision: boolean; price: string; basis: boolean }
type TestOutcome = { ok: true; ms: number } | { ok: false; reason: string }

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

function KeyDialog(props: { provider: ByokProvider | undefined; onClose: () => void; onSaved: () => void }) {
  const [key, setKey] = createSignal("")
  const [testing, setTesting] = createSignal(false)
  const [saving, setSaving] = createSignal(false)
  const [outcome, setOutcome] = createSignal<TestOutcome>()
  const test = async (provider: ByokProvider) => {
    setTesting(true)
    setOutcome(await modelsService.test({ compat: provider.compat, baseURL: provider.baseURL, apiKey: key(), model: provider.models[0] ?? "" }))
    setTesting(false)
  }
  const save = async (provider: ByokProvider) => {
    setSaving(true)
    const result = await modelsService.setKey(provider.id, key())
    setSaving(false)
    if (!result.ok) return toast.error("没能保存密钥", result.reason)
    toast.success(`${provider.name} 的密钥已保存`)
    props.onSaved()
    props.onClose()
  }
  return (
    <Show when={props.provider}>
      {(provider) => (
        <Dialog
          open
          onOpenChange={(open) => !open && props.onClose()}
          title={`${provider().name} 密钥`}
          footer={
            <>
              <Button variant="secondary" loading={testing()} disabledReason={key() ? undefined : { message: "先填写密钥" }} onClick={() => void test(provider())}>
                测试
              </Button>
              <Button variant="primary" loading={saving()} disabledReason={key() ? undefined : { message: "先填写密钥" }} onClick={() => void save(provider())}>
                保存
              </Button>
            </>
          }
        >
          <Input label="密钥" type="password" value={key()} onChange={setKey} placeholder="粘贴服务商给你的密钥" />
          <TestResult outcome={outcome()} />
        </Dialog>
      )}
    </Show>
  )
}

function EndpointTest() {
  const [input, setInput] = createSignal<ProviderTestInput>({ compat: "openai", baseURL: "", apiKey: "", model: "" })
  const [testing, setTesting] = createSignal(false)
  const [outcome, setOutcome] = createSignal<TestOutcome>()
  const patch = (value: Partial<ProviderTestInput>) => setInput((current) => ({ ...current, ...value }))
  const missing = () => (!input().baseURL ? "先填写地址" : !input().model ? "先填写模型名" : undefined)
  const run = async () => {
    setTesting(true)
    setOutcome(await modelsService.test(input()))
    setTesting(false)
  }
  return (
    <SettingGroup title="测试自定义节点">
      <div class="cp-models__endpoint">
        <Select
          label="接口类型"
          value={input().compat}
          options={[
            { value: "openai", label: "OpenAI 兼容" },
            { value: "anthropic", label: "Anthropic 兼容" },
          ]}
          onChange={(compat) => patch({ compat })}
        />
        <Input label="地址" type="url" value={input().baseURL} onChange={(baseURL) => patch({ baseURL })} placeholder="https://llm.example.com/v1" />
        <Input label="模型" value={input().model} onChange={(model) => patch({ model })} />
        <Input label="密钥" type="password" value={input().apiKey} onChange={(apiKey) => patch({ apiKey })} />
        <div class="cp-models__endpoint-actions">
          <Button variant="secondary" icon="zap" loading={testing()} disabledReason={missing() ? { message: missing()! } : undefined} onClick={() => void run()}>
            测试连通
          </Button>
        </div>
        <TestResult outcome={outcome()} />
      </div>
    </SettingGroup>
  )
}

export function ModelsProvidersPage() {
  const [catalog, { refetch: refetchCatalog }] = createResource(() => modelsService.catalog())
  const [keys, { refetch: refetchKeys }] = createResource(() => modelsService.keyStatus())
  onCleanup(modelsService.onCatalogChange(() => void refetchCatalog()))
  const [editing, setEditing] = createSignal<ByokProvider>()
  const [query, setQuery] = createSignal("")
  const removeKey = async (provider: ByokProvider) => {
    const result = await modelsService.removeKey(provider.id)
    if (!result.ok) return toast.error("没能移除密钥", result.reason)
    void refetchKeys()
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
        context: model.limit.context,
        output: model.limit.output,
        vision: model.imageInput,
        price: multiplierText(model),
        basis: model.id === value.pricingBasisModelId,
      }))
  })
  const columns: DataColumn<MatrixRow>[] = [
    { key: "name", label: "模型", sortable: true, render: (row) => <span>{row.name}{row.basis ? <Badge tone="outline">基准</Badge> : null}</span> },
    { key: "context", label: "上下文", align: "right", sortable: true, render: (row) => <span class="cp-num">{windowText(row.context)}</span> },
    { key: "output", label: "单次输出", align: "right", sortable: true, render: (row) => <span class="cp-num">{windowText(row.output)}</span> },
    { key: "vision", label: "识图", align: "center", render: (row) => (row.vision ? <Icon name="check" size={14} label="支持识图" /> : <span class="cp-dim">—</span>) },
    { key: "price", label: "价格", align: "right", render: (row) => <span class="cp-num">{row.price}</span> },
  ]
  return (
    <PageScaffold title="模型与服务商" variant="centered">
      <AsyncBoundary state={catalog.loading ? { phase: "loading" } : settle<EffectiveCatalog>(catalog())}>
        {(value: EffectiveCatalog) => (
          <>
            <SettingGroup title="自带密钥">
              <For each={value.byokProviders}>
                {(provider) => {
                  const state = () => keyStateText(keys()?.[provider.id])
                  const stored = () => keys()?.[provider.id]?.source === "keychain"
                  return (
                    <SettingRow
                      title={provider.name}
                      description={<Badge tone={state().tone}>{state().text}</Badge>}
                      control={
                        <div class="cp-models__row-actions">
                          <Show when={stored()}>
                            <Button variant="ghost" size="sm" onClick={() => void removeKey(provider)}>移除</Button>
                          </Show>
                          <Button variant="secondary" size="sm" onClick={() => setEditing(provider)}>
                            {stored() ? "更新密钥" : "设置密钥"}
                          </Button>
                        </div>
                      }
                    />
                  )
                }}
              </For>
            </SettingGroup>
            <SettingGroup title="平台模型" actions={<SearchInput label="搜索模型" placeholder="搜索模型" value={query()} onChange={setQuery} />}>
              <Show when={value.pricingBasisModelId === null}>
                <InlineNotice tone="warning">暂时拿不到平台价格,价格列不显示</InlineNotice>
              </Show>
              <DataTable label="平台模型" columns={columns} rows={matrix()} rowKey={(row) => row.id} dense />
            </SettingGroup>
          </>
        )}
      </AsyncBoundary>
      <EndpointTest />
      <KeyDialog provider={editing()} onClose={() => setEditing(undefined)} onSaved={() => void refetchKeys()} />
    </PageScaffold>
  )
}
