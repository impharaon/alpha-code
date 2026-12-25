// bun test preload —— **本包全部测试进程的环境声明处**(唯一一处)。
//
// 这个文件是 `#777` 的咽喉:一道门跑在什么环境里,由这里一次性声明,而不是由每个测试文件
// 各自记得。`packages/ui-mac/bunfig.toml` 的 `preload` 把它注入到每一个 `bun test` 进程 ——
// 包括 host 测试用 `Bun.spawnSync([process.execPath, "test", …], { cwd: packages/ui-mac })`
// 起的**子进程**(子进程 cwd 就是本包,于是读到同一份 bunfig)。新增一道门什么都不用记,
// 环境是默认给到的;想覆盖仍然可以在单条用例上显式写(显式值恒胜,已实测)。
//
// 每一条都必须是**声明 + 自陈**:静默地改环境等于把恒红换成假绿。

import { setDefaultTimeout } from "bun:test"

// ── ① UI 语言 ────────────────────────────────────────────────────────────────
// Consumed by src/renderer/i18n/index.ts detectLocale(), which prefers an explicit
// CODEPUPPY_UI_LOCALE over navigator sniffing. `||=` respects an override the caller already
// exported (e.g. to run the suite in another locale). Child processes spawned by tests
// (codepuppy-composer-model.component.test.ts) inherit this via process.env.
process.env.CODEPUPPY_UI_LOCALE ||= "zh"

// Main source tests run without Vite; declare their build environment explicitly.
process.env.ALPHA_ENV ||= "prod"

// ── ② 每条用例的默认超时(**只管单文件运行**,权威在 scripts/bun-test-floor.sh)────────
// bun 默认 5000ms,对「在子进程里跑一整套 `.cases.ts`」的 host 用例来说,那不是超时,
// 是**机器速度在替断言下判决**(2026-08-02 主线连红两天,三条即此)。
//
// ⚠️ 这一行的作用范围**远小于它看起来的样子** —— 实测(bun 1.3.14):
//   `setDefaultTimeout()` 从 preload 调用,**只对一次运行的第一个测试文件生效**;
//   `bun test src`(257 个文件)从第二个文件起就退回 5000ms。
//   最初的探针只跑了单文件,于是给出一个**假的通过** —— 观测手段自己有盲区。
//   `beforeAll(() => setDefaultTimeout(...))` 同样无效。跨全部文件唯一有效的是
//   `bun test --timeout N`,而那个 flag 现在由 `scripts/bun-test-floor.sh` 一处给出。
//
// 那为什么这里还留着:**host 起的子进程都是单文件运行**(`bun test <一个绝对路径>`),
// 它们的 argv 是 host 自己拼的、传不进 flag —— 那一半正好落在本行的有效范围内。
// 两处合起来才覆盖两种形状,两处都有行为闸看着(`src/main/gate-environment.test.ts`)。
//
// 取值 120s:与仓内已显式声明超时的那批同档(最慢的正当 host 在 CI 上实测 37.7s)。
// 需要把时长本身当断言的用例(如 artifact-quota 的 `}, 1000)`)照旧显式写,显式值恒胜。
setDefaultTimeout(120_000)

// ── ③ 平台:**只检测 + 自陈,不改** ────────────────────────────────────────────
// 本产品 ship 的桌面平台是 darwin + win32(ADR-026;`ext-install-planner.ts` 的
// `synthesizeManifest` 把 `compatibility.platforms` 写死成 `["darwin","win32"]`)。
// codepuppy-ci 的 runner 是 ubuntu ⇒ 凡是走到生产平台闸的用例,在写盘前就被拒:
//   `platform linux not supported by this entry — refusing before any disk write`
// 它们量到的是「runner 不是我们发布的平台」,不是它们存在的理由。
//
// ⚠️ 本票**试过**在这里全局钉 `process.platform = "darwin"`,在 codepuppy-ci 上实测**炸得更狠**:
// 14 个 renderer 测试文件整片挂在
//   `error: Cannot find module @rollup/rollup-darwin-x64`
// —— vite/rollup 按 `process.platform` 选原生可选依赖,而 linux runner 上装的是 linux 那份。
// 3752 pass 掉到 3625。**为了修 2 条而弄坏 14 个文件,那是把一处假红换成一片真红。**
// 教训写在这里而不是只写在票里:全局改环境的代价,必须在真环境里量过才算知道。
//
// 所以平台是**按需 opt-in**:需要走生产平台闸的 cases 文件自己调
// `test-component/pin-shipped-platform.ts` 的 `pinShippedPlatform()`(它同样会自陈)。
// 这里只负责让「本次运行的 host 不是发布平台」这件事**说出口** —— 一道门可以降级,
// 但不许静默降级;而看到这行的人才知道要去 opt-in。
export const SHIPPED_PLATFORMS = ["darwin", "win32"] as const
if (!(SHIPPED_PLATFORMS as readonly string[]).includes(process.platform)) {
  console.log(
    `[codepuppy-test-env] host platform "${process.platform}" is not one this product ships on ` +
      `(${SHIPPED_PLATFORMS.join("/")}). PLATFORM DEGRADED this run: any gate that reaches a production ` +
      `platform check refuses before doing anything, and measures the runner instead of the behaviour. ` +
      `Such gates must opt in via pinShippedPlatform() (test-component/pin-shipped-platform.ts).`,
  )
}

// ── ④ 构建产物:普通测试只读受控源,不读本机 build 输出(#1882 R-04)──────────────────
// 未设 = 0:spawnLocalServer 省略 resources 时选 source-only(只有 tracked resources/,没有生成的 document /
// launcher / Office 声明),不会因为本机恰好跑过 prebuild 就换一套行为,也不会因为没跑过就红。
// 只有显式消费重型产物的用例才置 1(development-build,读 out/generated-resources/)。只接受 0|1:
// 父 shell 残留一个别的值是配置错误,当场报出,不猜。
const buildOutputs = (process.env.CODEPUPPY_TEST_BUILD_OUTPUTS ??= "0")
if (buildOutputs !== "0" && buildOutputs !== "1")
  throw new Error(`[codepuppy-test-env] CODEPUPPY_TEST_BUILD_OUTPUTS must be 0 or 1, got ${JSON.stringify(buildOutputs)}`)
if (buildOutputs === "1")
  console.log("[codepuppy-test-env] CODEPUPPY_TEST_BUILD_OUTPUTS=1: this run reads the assembled out/generated-resources/ tree")

// ── ⑤ happy-dom 的 MutationObserver:从 observe() 到 disconnect() 强引用拿住回调 ─────────────
// happy-dom 20 在目标节点上只留一个 WeakRef 指向观察者的回调闭包(MutationObserverListener 里
// `callback: new WeakRef((record) => this.report(record))`),此外没有任何强引用 ⇒ 任意一次 GC 之后观察者静默停报,
// 后面的变化一条都记不到。负载下(整门并行)这就是「偶发红」:用例等的那条变化永远不来(session-mounted-slots
// 「模型区不闪」一例;`Bun.gc(true)` 每次复现,不强制 GC 时单跑约三次一次)。修在这里一次,对本包每个用 happy-dom
// 的测试都生效:observe() 之后把这次新挂到目标上的回调收在该观察者名下,disconnect() 时放掉。
// 只改测试进程里 happy-dom 的原型,生产代码不受影响。判据:src/main/gate-environment.test.ts 的 happy-dom 一条。
{
  const { dirname } = await import("node:path")
  // happy-dom 不是本包的直接依赖,沿 @happy-dom/global-registrator 解析 —— 与各测试 register() 用的是同一份模块。
  const happyDom = (path: string) =>
    Bun.resolveSync(`happy-dom/lib/${path}`, dirname(Bun.resolveSync("@happy-dom/global-registrator", import.meta.dir)))
  const { mutationListeners } = (await import(happyDom("PropertySymbol.js"))) as { mutationListeners?: symbol }
  const { default: HappyMutationObserver } = (await import(happyDom("mutation-observer/MutationObserver.js"))) as {
    default: { prototype: MutationObserver }
  }
  if (typeof mutationListeners !== "symbol")
    throw new Error("[codepuppy-test-env] happy-dom 不再导出 PropertySymbol.mutationListeners —— 观察者回调的保活失效,先改这里")
  type Listener = { callback: WeakRef<object> }
  const listenersOf = (target: Node | null | undefined) =>
    (target as unknown as Record<symbol, Listener[] | undefined> | null | undefined)?.[mutationListeners]
  const held = new WeakMap<MutationObserver, object[]>()
  const { observe, disconnect } = HappyMutationObserver.prototype
  HappyMutationObserver.prototype.observe = function (this: MutationObserver, target: Node, options?: MutationObserverInit) {
    const before = new Set(listenersOf(target) ?? [])
    observe.call(this, target, options)
    const after = listenersOf(target)
    if (!Array.isArray(after))
      throw new Error("[codepuppy-test-env] happy-dom 的观察目标上找不到 mutationListeners —— 观察者回调的保活失效,先改 scripts/test-preload.ts ⑤")
    const added = after.filter((listener) => !before.has(listener)).flatMap((listener) => listener.callback.deref() ?? [])
    held.set(this, [...(held.get(this) ?? []), ...added])
  }
  HappyMutationObserver.prototype.disconnect = function (this: MutationObserver) {
    disconnect.call(this)
    held.delete(this)
  }

  // ── ⑥ happy-dom 的节点打印成一行 ──────────────────────────────────────────────
  // 每个节点都连着整张页面与它的 window。`expect(节点).toBeNull()` 一失败,bun 就把这一切写进失败信息:会话页一条
  // 8.3 亿字符,同步写 4 秒。`waitFor(() => expect(节点).toBeNull())` 因此第一眼没等到就把等待时间用完了,而那一行其实几毫秒后就没了
  // (session-mounted-slots「移除」一例的「偶发红」,整门的日志也因此有 834 MB)。`toEqual` 的逐项对照不走这里,节点别用它比。
  // 判据:src/main/gate-environment.test.ts 的「一行」一条。
  const { default: HappyNode } = (await import(happyDom("nodes/node/Node.js"))) as { default: { prototype: Node } }
  Object.defineProperty(HappyNode.prototype, Symbol.for("nodejs.util.inspect.custom"), {
    configurable: true,
    writable: true,
    value(this: Node) {
      const attributes = [...((this as Element).attributes ?? [])].map((attribute) => ` ${attribute.name}="${attribute.value}"`)
      return `<${this.nodeName.toLowerCase()}${attributes.join("")}> ${this.textContent?.trim() ?? ""}`.slice(0, 300)
    },
  })
}
