import { transformAsync } from "@babel/core"
import presetTypescript from "@babel/preset-typescript"
import { GlobalRegistrator } from "@happy-dom/global-registrator"
import { afterAll, afterEach, beforeEach, describe, expect, mock, test } from "bun:test"
import presetSolid from "babel-preset-solid"

GlobalRegistrator.register()
const solid = await import("solid-js/dist/solid.js")
mock.module("solid-js", () => solid)
const solidWeb = await import("solid-js/web/dist/web.js")
mock.module("solid-js/web", () => solidWeb)
const solidStore = await import("solid-js/store/dist/store.js")
mock.module("solid-js/store", () => solidStore)

// 首页右栏没有会话:文件面板只认项目目录(经真原生客户端读假引擎的 /api/fs/list),终端 channel 按目录铸。
const terminalScopes: string[] = []
const filesByDirectory: Record<string, Array<{ path: string; type: "file" | "directory" }>> = {
  "/work/alpha": [{ path: "alpha-only.ts", type: "file" }],
  "/work/beta": [{ path: "beta-only.ts", type: "file" }],
}

Bun.plugin({
  name: "home-right-panel-component-test",
  setup(builder) {
    builder.onLoad({ filter: /packages\/ui-mac\/src\/.*\.tsx$/ }, async (args) => {
      const transformed = await transformAsync(await Bun.file(args.path).text(), {
        filename: args.path,
        presets: [
          [presetSolid, { generate: "dom", hydratable: false }],
          [presetTypescript, { allExtensions: true, isTSX: true, onlyRemoveTypeImports: true }],
        ],
        sourceMaps: "inline",
      })
      return { contents: transformed?.code ?? "", loader: "js" }
    })
  },
})

// 终端宿主是窗口外壳的工作区终端;这里只记右栏为哪个目录铸 channel(生产函数的入参),不起 PTY。
const terminalChannel = await import("../src/renderer/stores/terminal-channel")
mock.module("../src/renderer/stores/terminal-channel", () => ({
  ...terminalChannel,
  useTerminalEngineChannel: (identity: { directory: string } | undefined) => {
    if (identity) terminalScopes.push(identity.directory)
    return undefined
  },
}))
const { fakeEngine, fakeEngineServer, EngineProviders } = await import("./fake-engine.fixture")
const { HomeRightPanel } = await import("../src/renderer/codepuppy-ui/home-right-panel")
const rightPanel = await import("../src/renderer/codepuppy-ui/session-workspace/right-panel-state")
const { requestPreview, pendingPreview, takePreview } = await import("../src/renderer/features/preview/file-request")
const disposers: Array<() => void> = []

let engine = fakeEngine()
const listedDirectories = () => engine.calls.filter((call) => call.path === "/api/fs/list").map((call) => call.query.get("location[directory]"))

// 预览里打开运行产物只会碰到这一个 IPC:清单里查不到这件(没有云端描述)⇒ 预览位如实说找不到。
const inspected: string[] = []
;(window as unknown as { api: unknown }).api = {
  runArtifacts: {
    inspect: async (directory: string, runId: string, artifactId: string) => {
      inspected.push(`${directory}|${runId}|${artifactId}`)
      return { ok: false, reason: "清单里没有这件" }
    },
  },
}

beforeEach(() => {
  engine = fakeEngine()
  Object.assign(engine.state.files, filesByDirectory)
  terminalScopes.splice(0)
  inspected.splice(0)
  rightPanel.setRightPanelOpen(false)
  localStorage.clear()
})

afterEach(() => {
  disposers
    .splice(0)
    .reverse()
    .forEach((dispose) => dispose())
  document.body.replaceChildren()
  void takePreview(pendingPreview()?.directory)
})

afterAll(() => GlobalRegistrator.unregister())

async function settle() {
  await new Promise((resolve) => setTimeout(resolve, 1))
  await Promise.resolve()
}

function mountHome(directory: () => string | undefined, serverKey: () => string | undefined = () => "sidecar") {
  const host = document.createElement("div")
  document.body.append(host)
  const server = fakeEngineServer(engine)
  disposers.push(
    solidWeb.render(
      () => solid.createComponent(EngineProviders, { server, get children() { return solid.createComponent(HomeRightPanel, { directory, serverKey }) } }),
      host,
    ),
  )
  return host
}

// 首页右栏与会话页是同一个 SessionRightRail(DESIGN-v033-plugins-preview-office §4.11):设计系统页签 + 唯一动态「预览」;没有「审查」。
const tabs = (host: HTMLElement) =>
  [...host.querySelectorAll<HTMLElement>(".pv-rail-root .ui-tab")].map((tab) => {
    const name = tab.cloneNode(true) as HTMLElement
    name.querySelectorAll(".ui-status, .ui-badge").forEach((node) => node.remove())
    return name.textContent
  })
const railTab = (host: HTMLElement) => host.querySelector(".pv-rail-root")?.getAttribute("data-rail-tab")
const files = (host: HTMLElement) =>
  [...host.querySelectorAll<HTMLElement>('.pv-files [aria-label="工作区文件"] [role="treeitem"] .grow')].map((row) => row.textContent)

describe("desktop-ui-refresh BR-05 home right panel", () => {
  test("closed: nothing mounts and no directory is touched; open: only 文件 / 终端 for the selected project", async () => {
    const [directory] = solid.createSignal<string | undefined>("/work/alpha")
    const host = mountHome(directory)
    await settle()
    expect(host.querySelector("[data-codepuppy-session-rail-host]")).toBeNull()
    expect(listedDirectories()).toEqual([])
    expect(terminalScopes).toEqual([])

    rightPanel.setRightPanelOpen(true)
    await settle()
    expect(tabs(host)).toEqual(["文件", "终端"])
    expect(railTab(host)).toBe("files")
    // 文件树读的是当前项目目录,没有会话也能列出来。
    expect(listedDirectories()).toEqual(["/work/alpha"])
    expect(files(host)).toEqual(["alpha-only.ts"])
    // 终端 provider 按同一个项目目录绑定。
    expect(terminalScopes).toEqual(["/work/alpha"])
  })

  test("switching the selected project remounts the panel on the new directory; the old tree never leaks", async () => {
    const [directory, setDirectory] = solid.createSignal<string | undefined>("/work/alpha")
    const host = mountHome(directory)
    rightPanel.setRightPanelOpen(true)
    await settle()
    expect(files(host)).toEqual(["alpha-only.ts"])

    setDirectory("/work/beta")
    await settle()
    expect(files(host)).toEqual(["beta-only.ts"])
    expect(terminalScopes).toEqual(["/work/alpha", "/work/beta"])
    expect(tabs(host)).toEqual(["文件", "终端"])
  })

  test("no resolved project (or no server) yet: even when open, there is nothing to scope the panel to", async () => {
    const [directory, setDirectory] = solid.createSignal<string | undefined>(undefined)
    const host = mountHome(directory)
    rightPanel.setRightPanelOpen(true)
    await settle()
    expect(host.querySelector("[data-codepuppy-session-rail-host]")).toBeNull()
    expect(terminalScopes).toEqual([])

    // 默认工作区解析出来之后右栏就出现(未选项目 = 默认工作区)。
    setDirectory("/work/alpha")
    await settle()
    expect(tabs(host)).toEqual(["文件", "终端"])
  })

  // 云作业结果「打开」(DESIGN-v033-plugins-preview-office §4.9):窗口投递一次性预览请求后开一段这个项目的新对话,
  // 首页 / 新对话页的右栏(都是 HomeRightPanel)见到本项目的请求先展开,取走后在唯一预览位打开这件运行产物。
  test("a run-artifact request for this project opens the rail and shows the artifact in the one preview tab; another project's request is left alone", async () => {
    const [directory] = solid.createSignal<string | undefined>("/work/alpha")
    const host = mountHome(directory)
    await settle()
    requestPreview({ directory: "/work/beta", target: { kind: "RunArtifact", runId: "job_9", artifactId: "art_9" } })
    await settle()
    expect(host.querySelector("[data-codepuppy-session-rail-host]")).toBeNull()
    expect(pendingPreview()?.directory).toBe("/work/beta")

    requestPreview({ directory: "/work/alpha", target: { kind: "RunArtifact", runId: "job_42", artifactId: "art_1" } })
    await settle()
    await settle()
    expect(host.querySelector("[data-codepuppy-session-rail-host]")).not.toBeNull()
    expect(pendingPreview()).toBeUndefined()
    expect(railTab(host)).toBe("preview")
    expect(host.querySelector("[data-preview-source='RunArtifact']")).not.toBeNull()
    expect(inspected).toEqual(["/work/alpha|job_42|art_1"])
    expect(tabs(host)).toEqual(["文件", "终端", "art_1"])
  })

  test("a request posted before the project's page mounts (opening a deliverable from another project) is taken when the rail mounts on that directory", async () => {
    requestPreview({ directory: "/work/beta", target: { kind: "RunArtifact", runId: "job_7", artifactId: "art_7" } })
    const [directory] = solid.createSignal<string | undefined>("/work/beta")
    const host = mountHome(directory)
    await settle()
    await settle()
    expect(pendingPreview()).toBeUndefined()
    expect(railTab(host)).toBe("preview")
    expect(host.querySelector("[data-preview-source='RunArtifact']")).not.toBeNull()
    expect(inspected).toEqual(["/work/beta|job_7|art_7"])
  })
})
