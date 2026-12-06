// REQ-136 wiring contract:the one verified catalog MCP exit may carry the route's project D;
// skill/agent/plugin/cloud/bundle/package remain global-only. Main remains the admission authority.
// Hook mounting depends on the engine client + Solid browser runtime, so this file locks the
// production call graph while use-extensions-ipc.test.ts exercises the pure target/state helpers.
import { describe, expect, test } from "bun:test"
import { readFileSync, readdirSync } from "node:fs"
import { join, relative, resolve } from "node:path"

const here = import.meta.dir

/** 提取每个 `installCatalog(` 调用的实参文本(括号配平;跳过注释里的提及)。 */
function installCatalogCallArgs(source: string): string[] {
  const out: string[] = []
  const needle = "installCatalog("
  let idx = source.indexOf(needle)
  while (idx !== -1) {
    const lineStart = source.lastIndexOf("\n", idx) + 1
    const linePrefix = source.slice(lineStart, idx).trimStart()
    if (!linePrefix.startsWith("//") && !linePrefix.startsWith("*") && !linePrefix.startsWith("/*")) {
      let depth = 1
      let i = idx + needle.length
      while (i < source.length && depth > 0) {
        if (source[i] === "(") depth++
        else if (source[i] === ")") depth--
        i++
      }
      out.push(source.slice(idx + needle.length, i - 1))
    }
    idx = source.indexOf(needle, idx + needle.length)
  }
  return out
}

const read = (rel: string) => readFileSync(join(here, rel), "utf8")
const functionSlice = (source: string, name: string, nextName: string) =>
  source.slice(source.indexOf(`async function ${name}(`), source.indexOf(`async function ${nextName}(`))

describe("REQ-136 wiring: only catalog MCP may submit Current project", () => {
  test("use-extensions.ts keeps one scoped MCP exit and five literal-global non-MCP exits", () => {
    const source = read("use-extensions.ts")
    const calls = installCatalogCallArgs(source)
    expect(calls).toHaveLength(6)

    const mcpCalls = installCatalogCallArgs(functionSlice(source, "addMcp", "persistAndConnectMcp"))
    expect(mcpCalls).toHaveLength(1)
    expect(mcpCalls[0]).toContain("scope: target.target")

    // Six legacy planner exits remain: addMcp above is scoped; the five below are literal-global.
    // BC2b retired importSkillFolder. The next method after installCatalogIntent is now installPackage,
    // whose ID-only bridge leaves package effect to main; it is not another installCatalog exit.
    const globalOnly = [
      ["installSkill", "installPlugin"],
      ["installPlugin", "installAgentEntry"],
      ["installAgentEntry", "installCatalogIntent"],
      ["installCatalogIntent", "installPackage"],
      ["enableCloud", "updateEntry"],
    ] as const
    const packageExit = functionSlice(source, "installPackage", "setPackageState")
    expect(packageExit).toContain("extIpc.installPackage(packageId)")
    expect(installCatalogCallArgs(packageExit)).toEqual([])
    for (const [name, nextName] of globalOnly) {
      const exit = installCatalogCallArgs(functionSlice(source, name, nextName))
      expect(exit).toHaveLength(1)
      expect(exit[0]).toContain(`scope: { scope: "global" }`)
      expect(exit[0]).not.toContain(`"project"`)
    }
  })

  test("extension-hub.tsx:一个 installCatalog 调用都不许有(`#810` 收口)", () => {
    // 呈现层不得自己出站。这条从「三个调用点都得写对 scope」收紧成「一个都不许有」——
    // 直连回来一个,引擎重扫就对它默认放行,而那是静默的。
    expect(installCatalogCallArgs(read("extension-hub.tsx"))).toHaveLength(0)
  })

  test("整个 renderer 树无其它 installCatalog 调用文件(新入口必须显式登记)", () => {
    const rendererRoot = resolve(here, "..")
    const withCalls: string[] = []
    const walk = (dir: string): void => {
      for (const e of readdirSync(dir, { withFileTypes: true })) {
        const abs = join(dir, e.name)
        if (e.isDirectory()) walk(abs)
        else if (
          (e.name.endsWith(".ts") || e.name.endsWith(".tsx")) &&
          !e.name.endsWith(".test.ts") &&
          !e.name.endsWith(".test.tsx") &&
          installCatalogCallArgs(readFileSync(abs, "utf8")).length > 0
        )
          withCalls.push(relative(rendererRoot, abs))
      }
    }
    walk(rendererRoot)
    expect(withCalls.sort()).toEqual(["extensions/use-extensions.ts"])
  })

  // REQ-234 `#1531`:确认框与授权两阶段控制器抽到 install-confirm.tsx(定制中心与 agent 安装守望者共用同一份),
  // 下面两条锚随之读那份文件 —— 守的东西不变:作用域只能是路由给的 D、没有安装时的目录选择器、授权重驱带着选定的作用域。
  test("MCP confirmation uses route-gated native radios and no install-time directory picker", () => {
    const source = read("install-confirm.tsx")
    const hub = read("extension-hub.tsx")
    const start = source.indexOf('<fieldset class="codepuppy-ext-install-scope" data-install-scope="mcp">')
    const scope = source.slice(start, source.indexOf("</fieldset>", start))
    const confirmation = `${source}${hub.slice(hub.indexOf("{/* Install confirmation"))}`
    expect(hub.indexOf("{/* Install confirmation")).toBeGreaterThan(0)
    expect(start).toBeGreaterThan(0)
    expect(scope).toContain('type="radio"')
    expect(scope).toContain('value="global"')
    expect(scope).toContain('checked={c.installScope() === "global"}')
    expect(scope).toContain('<Show when={c.projectDir()}>')
    expect(scope).toContain('value="project"')
    expect(scope).not.toMatch(/openFilePicker|showOpenDialog|workspaceDefaultDir|workspaceEnsureDefault|type="file"/)
    expect(confirmation).not.toMatch(/openFilePicker|showOpenDialog|workspaceDefaultDir|workspaceEnsureDefault|type="file"/)
    expect(source).toContain('const [installScope, setInstallScope] = createSignal<CatalogInstallScopeChoice>(DEFAULT_CATALOG_INSTALL_SCOPE)')
    const open = source.slice(source.indexOf("const openInstallConfirmation ="), source.indexOf("// T5:", source.indexOf("const openInstallConfirmation =")))
    expect(open.indexOf("setInstallScope(DEFAULT_CATALOG_INSTALL_SCOPE)")).toBeGreaterThanOrEqual(0)
    expect(open.indexOf("setInstallScope(DEFAULT_CATALOG_INSTALL_SCOPE)")).toBeLessThan(
      open.indexOf("setConfirming(entry)"),
    )
    expect(source.match(/setConfirming\((?!null\))/g)).toHaveLength(1)
    // 只有一份控制器:定制中心自己不再持有确认框状态
    expect(hub.match(/setConfirming\(|createSignal<CatalogInstallScopeChoice>/g)).toBeNull()
    expect(source.slice(source.lastIndexOf("<Show", start), start)).toContain(
      '<Show when={entry().type === "mcp"}>',
    )
  })

  test("authorization redrive keeps the chosen scope and project rows consume main's safe state", () => {
    const source = read("extension-hub.tsx")
    const confirm = read("install-confirm.tsx")
    const hook = read("use-extensions.ts")
    expect(confirm).toContain("projectDir: selectedProjectDir")
    expect(confirm).toContain("deps.install(e, secretsArg, undefined, scope, selectedProjectDir)")
    expect(confirm).toContain("deps.install(a.entry, a.secrets, decision, a.scope, a.projectDir)")
    expect(confirm).toContain('const selectedProjectDir = scope === "project" ? deps.projectDir() : undefined')
    // 定制中心那一个实例:确认之后装的那一下就是 onAdd(作用域与项目目录原样透传)
    expect(source).toContain("install: (entry, secrets, authorization, scope, selectedProjectDir) => onAdd(entry, secrets, authorization, scope, selectedProjectDir)")
    expect(source).toContain("addMcpEntry(e, secrets, true, authorization, scope, selectedProjectDir)")
    expect(source).toContain("projectMcpStatusView(row.receipt.projectMcpState)")
    expect(source).toContain("sdkMcpStatusForReceipt(r, ext.store.mcp)")
    expect(source).toContain("nameOnlyLiveMcpIsUnambiguousGlobal(s.name, ext.store.projectReceipts)")
    expect(source).toContain('else if (res.reason === "reload-pending") flash(t("codepuppy.ext.addedPendingReload"))')
    // REQ-234 `#1529`:renderer 不再 dispose 任何实例 —— 重载只经 `ext-reload-request` 交给 ext 调度器;
    // 项目 MCP 装完由 main 安装体请求**只重载该项目目录**,这里只重读该项目的收据与三档状态。
    expect(hook).not.toContain(".dispose(")
    // DESIGN-v033-core-reliability §4.4(#1919):每个请求带来源,force 只随用户「立即重载」。
    expect(hook).toContain('extIpc.reloadRequest(force ? { origin: "user-reload-now", scope, items, reason, force: true } : { origin: "ledger-commit", scope, items, reason })')
    expect(hook).toContain('loadInstalls(target.target.scope === "project" ? target.target.projectDir : undefined)')
    expect(hook).toContain('if (event.type === "server.instance.disposed") {')
    const onAdd = source.slice(source.indexOf("const onAdd = async"), source.indexOf("const closePackageAuthz ="))
    expect(onAdd.indexOf('if (scope === "project" && e.type !== "mcp")')).toBeLessThan(
      onAdd.indexOf('if (e.type === "mcp")'),
    )
  })

  test("same-name scoped rows stay independent through rendering and project uninstall", () => {
    const source = read("extension-hub.tsx")
    const hook = read("use-extensions.ts")
    expect(source).toContain('key: `${r.type}:${r.name}:project`')
    expect(source).toContain('for (const r of ext.store.receipts)')
    expect(source).toContain('for (const r of ext.store.projectReceipts)')
    expect(source).toContain("data-project-mcp-state={project().state}")
    const routeEffect = hook.slice(hook.lastIndexOf("createEffect(() =>"), hook.indexOf("// #408:会话结束事件"))
    expect(routeEffect).toContain("withoutProjectOnlyLiveMcp(mcp, projectReceipts, receipts)")
    expect(routeEffect.indexOf('setStore("projectReceipts", [])')).toBeLessThan(
      routeEffect.indexOf("void loadInstalls()"),
    )
    expect(routeEffect.indexOf('setStore("projectReceipts", [])')).toBeLessThan(
      routeEffect.indexOf("void loadStatus()"),
    )
    const uninstall = functionSlice(hook, "uninstall", "setInstallState")
    expect(uninstall).toContain('receipt.scope === "project"')
    // DESIGN-v033-core-reliability §4.4(#1919):项目 MCP 由 main 托管收敛就地移除,渲染进程不再补发重载(行为见 hub-three-pages.cases.ts)。
    expect(uninstall).not.toContain("requestReload(")
    // I-11:全局 MCP 的运行时移除归 main 的 convergeManagedMcp;项目分支照旧在前、渲染进程不再按名断开全局连接器。
    expect(uninstall).not.toContain("client?.mcp.disconnect")
    expect(source).toContain('res.reason === "reload-pending"')
    expect(source).toContain('t("codepuppy.ext.statePendingReload")')
  })

  test("main projects consent first and probes only the resolved current project", () => {
    const source = read("../../main/ext-ipc.ts")
    const state = source.slice(source.indexOf("const projectMcpState ="), source.indexOf("const hubViewChangedListeners ="))
    expect(state).toContain('return "awaiting-consent"')
    expect(state).toContain('return "consent-denied"')
    expect(state).toContain('return "disabled"')
    expect(state).toContain("probeProjectMcpActivation(name, projectDir, awaitServer)")
    expect(state.indexOf("hasExtensionsDecision")).toBeLessThan(state.indexOf("extensionsGranted"))
    expect(state.indexOf("extensionsGranted")).toBeLessThan(state.indexOf('if (disabled) return "disabled"'))
    expect(state.indexOf('if (disabled) return "disabled"')).toBeLessThan(
      state.indexOf("probeProjectMcpActivation"),
    )
    expect(state).not.toContain("withExtensionsConsent")
    expect(source).toContain("disabledMcpNames.has(receipt.name)")
    // REQ-234 `#1529`:项目提交只请求重载**该项目目录**,绝不借道 name-only 的 global 重载 / 状态。
    const planner = read("../../main/ext-install-planner.ts")
    const transaction = read("../../main/packages-store/packages.ts")
    expect(planner).toContain('intent.scope.scope === "global" ? "global" : { project: intent.scope.projectDir }')
    expect(planner).toContain('installDesktopPackageV1(intent.catalogId, deps, intent.scope.scope === "global" ? "global" : { project: intent.scope.projectDir })')
    expect(transaction).toContain('{ kind: "engine-reload", scope: scope.projectPath ? { project: scope.projectPath } : "global" }')
  })
})
