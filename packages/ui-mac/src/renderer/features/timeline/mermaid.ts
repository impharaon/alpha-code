// 流程图富块的离线排版(ADR-058 决定 4,spec AC-08):第一次遇到 ```mermaid 才按需加载排版器,不进首屏包。
//
// 排版器跑在 strict 安全级、关闭 HTML 标签(不产生 foreignObject);它给出的 SVG 字符串再由 DOMPurify
// 单独净化一遍才进页面。语法有误时先在 parse 阶段拦下(不建任何临时节点),渲染阶段万一失败也把排版器
// 挂到 body 上的临时节点清掉,不留孤儿。全局配置一次只给一个主题,所以排版串行进行。
import createDOMPurify from "dompurify"

export type MermaidTheme = "default" | "dark"
export type MermaidResult = { ok: true; svg: string } | { ok: false; error: string }
export type MermaidRenderer = (source: string, theme: MermaidTheme) => Promise<MermaidResult>

type MermaidApi = {
  initialize(config: Record<string, unknown>): void
  parse(text: string, options?: { suppressErrors?: boolean }): Promise<unknown>
  render(id: string, text: string): Promise<{ svg: string }>
}

/** 当前界面是深色还是浅色:应用固定了就跟应用,否则跟系统。 */
export function currentMermaidTheme(): MermaidTheme {
  const pinned = document.documentElement.dataset.colorScheme
  if (pinned === "dark") return "dark"
  if (pinned === "light") return "default"
  return typeof matchMedia === "function" && matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "default"
}

let purifier: ReturnType<typeof createDOMPurify> | undefined

/** 排版器产出的 SVG 不直接信任:只留 SVG 元素,去掉脚本、foreignObject 与事件属性。 */
export function sanitizeMermaidSvg(svg: string): string {
  purifier ??= createDOMPurify(window)
  return purifier.sanitize(svg, {
    USE_PROFILES: { svg: true, svgFilters: true },
    ADD_TAGS: ["style"],
    FORBID_TAGS: ["script", "foreignObject"],
    FORBID_ATTR: ["onload", "onerror", "onclick"],
  })
}

/** 排版器的英文报错只取第一行要点,前面说清是语法问题。 */
export function mermaidErrorText(error: unknown): string {
  const raw = error instanceof Error ? error.message : typeof error === "string" ? error : ""
  const at = /Parse error on line (\d+)/i.exec(raw)
  if (at) return `流程图语法有误:第 ${at[1]} 行附近`
  if (/No diagram type detected/i.test(raw)) return "流程图语法有误:第一行要写图的类型,例如 flowchart TD"
  const line = (raw.split("\n").map((part) => part.trim()).find(Boolean) ?? "").replace(/[:：]$/, "")
  const detail = line.length > 160 ? `${line.slice(0, 157)}…` : line
  return detail ? `流程图语法有误:${detail}` : "流程图语法有误"
}

let loading: Promise<MermaidApi> | undefined
let configured: MermaidTheme | undefined
let queue: Promise<unknown> = Promise.resolve()
let sequence = 0

function load(): Promise<MermaidApi> {
  loading ??= import("mermaid").then((module) => module.default as unknown as MermaidApi)
  return loading
}

function configure(api: MermaidApi, theme: MermaidTheme) {
  if (configured === theme) return
  api.initialize({ startOnLoad: false, securityLevel: "strict", htmlLabels: false, flowchart: { htmlLabels: false }, theme })
  configured = theme
}

function removeOrphans(id: string) {
  for (const candidate of [id, `d${id}`, `i${id}`]) document.getElementById(candidate)?.remove()
}

async function renderNow(source: string, theme: MermaidTheme): Promise<MermaidResult> {
  let api: MermaidApi
  try {
    api = await load()
  } catch {
    return { ok: false, error: "流程图排版组件没能加载,上面显示的是原文" }
  }
  configure(api, theme)
  try {
    await api.parse(source)
  } catch (error) {
    return { ok: false, error: mermaidErrorText(error) }
  }
  const id = `cp-mermaid-${++sequence}`
  try {
    const { svg } = await api.render(id, source)
    const clean = sanitizeMermaidSvg(svg)
    return clean.includes("<svg") ? { ok: true, svg: clean } : { ok: false, error: "流程图没能排出图形" }
  } catch (error) {
    return { ok: false, error: mermaidErrorText(error) }
  } finally {
    removeOrphans(id)
  }
}

/** 默认排版:按需加载、串行、净化。 */
export const renderMermaid: MermaidRenderer = (source, theme) => {
  const next = queue.then(() => renderNow(source, theme))
  queue = next.catch(() => undefined)
  return next
}
