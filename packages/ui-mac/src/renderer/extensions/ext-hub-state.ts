// Session-transient open/close state for the Extension Hub (定制中心), the shell's extensions mode page.
// A module-level signal — there is a single hub — mirroring sidebar-state.ts. Not persisted across
// launches: the hub always starts closed on launch; only a reload of the same window (a sidecar restart,
// I-11 / BR-07) brings it back as it was (reload-place-store.ts).
//
// #1908:从外面进入定制中心(`openExtHubAt` / `openPackageManagement`)先经外壳切到定制中心模式 —— 外壳在
// shell/mode.ts 里用 `bindHubEntry` 登记那一步(本模块不能反过来 import 外壳,那是环)。每一次进入或换分类计一次
// 导航(`hubNavigation`),定制中心据此离开旧的详情 / 管理页。

import { createSignal } from "solid-js"
import { placeAfterReload, rememberHub } from "../reload-place-store"

const [open, setOpenSignal] = createSignal(false)
/** I-11 / BR-07:开关状态与页签随本窗口的整页重载留下(reload-place.ts);新窗口与冷启动照旧关着。 */
const setOpen = (value: boolean | ((prev: boolean) => boolean)) => {
  const next = setOpenSignal(value)
  rememberHub(next ? { section: section() } : undefined)
  return next
}

// REQ-019 T1:hub 顶部横向 tab 分区(横向导航 + 详情面包屑)。`#1594`(REQ-236 批准稿 `#hub-tabs`):
// 九个页签收成连接器 / 技能 / 助手三页 —— 推荐、套件、云能力成了连接器页的分组,已安装成了每页顶部一组,
// 导入收进每页的「添加」下拉。模块级 = session 内记住上次分区,重开 hub 回到原处;不落盘(下次启动回「连接器」)。
// #2000(样张 #shell-hub):第四类「扩展包」—— 一页列出所有扩展包(已安装的与可添加的)。
export type HubSection = "connectors" | "skills" | "agents" | "packages"

const [section, setSectionSignal] = createSignal<HubSection>("connectors")
const setSection = (value: HubSection) => {
  setSectionSignal(value)
  if (open()) rememberHub({ section: value })
}
const HUB_SECTIONS: readonly HubSection[] = ["connectors", "skills", "agents", "packages"]

// 进入定制中心的那一步:缺省只把定制中心打开;外壳登记后改为切到定制中心模式(同时关掉设置与自动化)。
let enterHub: () => void = () => setOpen(true)

/** 外壳登记「进入定制中心」的做法(shell/mode.ts 装载时调用一次)。 */
export function bindHubEntry(enter: () => void): void {
  enterHub = enter
}

const [navigation, setNavigation] = createSignal(0)
const bumpHubNavigation = () => setNavigation((count) => count + 1)

// 外壳的那一步(setShellMode("extensions"))会回调 setExtHubOpen(true);回调时只把定制中心打开,不再进一次。
let entering = false
/**
 * 进入定制中心:先计一次导航,再经外壳切模式、打开。调用方在这之前已定好分区、定位与管理目标 ——
 * 定制中心挂载时直接停在目标那一页,不先在旧分区开一下再换。
 */
function enter(): void {
  bumpHubNavigation()
  entering = true
  try {
    enterHub()
  } finally {
    entering = false
  }
  setOpen(true)
}

/** 导航计数:进入定制中心或换分类各加一;定制中心据此回到列表或停到目标包。 */
export function hubNavigation(): number {
  return navigation()
}

/** 本窗口整页重载(sidecar 换代)之后回到重载前:定制中心开着就照旧开着、停在原页签。模块装载时调用一次。 */
export function restoreHubAfterReload(): void {
  const hub = placeAfterReload().hub
  if (!hub) return
  const saved = HUB_SECTIONS.find((value) => value === hub.section)
  if (saved) setSectionSignal(saved)
  setOpenSignal(true)
}

export function hubSection(): HubSection {
  return section()
}

export function setHubSection(value: HubSection): void {
  setSection(value)
  bumpHubNavigation()
}

// `#1691`:从「未恢复问题」入口的「查看」打开时要定位的那一行(已安装行键)。那一行出现即取走(滚到可见并高亮);
// 一直没有那一行(已卸载、被移除)就什么都不做,hub 关闭时作废,免得之后装回来时莫名高亮。
const [locate, setLocate] = createSignal<string | undefined>()

/** 一个已装包装在哪里:全局,或某个项目里(同一个包可以两处都装)。 */
export type PackageScopeRef = { kind: "global" } | { kind: "project"; projectPath: string }
/** 要打开的管理页:包 id,加上作用域(给了就按 id 与作用域一起找;没给只按 id)。 */
export type PackageManagementTarget = {
  packageId: string
  scope?: PackageScopeRef
  /** #1994 §4.3.3:进管理页即打开的那一步(缺密钥 / 缺授权);只用一次。 */
  stage?: "prompt_api_key" | "prompt_oauth"
}
const [management, setManagement] = createSignal<PackageManagementTarget | undefined>()

/** 从任一入口打开某个已装扩展包的管理页,停在 `section` 那一页(调用方给包所在的页,见 `packageSections`;缺省连接器页)。 */
export function openPackageManagement(packageId: string, section: HubSection = "connectors", scope?: PackageScopeRef, stage?: PackageManagementTarget["stage"]): void {
  setSection(section)
  setLocate(undefined)
  setManagement({ packageId, ...(scope ? { scope } : {}), ...(stage ? { stage } : {}) })
  enter()
}

/** 定制中心取走这一次的管理目标(一次性):包 id 与作用域。 */
export function takePackageManagementRequest(): PackageManagementTarget | undefined {
  const target = management()
  setManagement(undefined)
  return target
}

/** 只要包 id 的取法(时间线卡片、问题入口的判据读它)。 */
export function takePackageManagementTarget(): string | undefined {
  return takePackageManagementRequest()?.packageId
}

/** 已安装行的键:hub 的行与指向它的来源共用这一个写法。 */
export function installedRowKey(type: string, name: string): string {
  return `${type}:${name}`
}

/** 打开 hub 到某一页;给了 `target`(已安装行键)就定位到那一行。 */
export function openExtHubAt(value: HubSection, target?: string): void {
  setManagement(undefined)
  setSection(value)
  setLocate(target)
  enter()
}

/** 行键是当前定位目标时取走它(返回 true);读取是响应式的,行在 effect 里调用即可等到目标出现。 */
export function takeHubLocateTarget(key: string): boolean {
  if (locate() !== key) return false
  setLocate(undefined)
  return true
}

export function extHubOpen(): boolean {
  return open()
}

/**
 * 打开:与其它入口一样经外壳进入(「未恢复问题 → 查看」、项目信任提示从设置页也能切过来)并计一次导航;
 * 外壳切模式时回调到这里,只把定制中心打开。关闭:定位与管理目标一并作废。
 */
export function setExtHubOpen(value: boolean): void {
  if (!value) {
    setLocate(undefined)
    setManagement(undefined)
    setOpen(false)
    return
  }
  if (entering) {
    setOpen(true)
    return
  }
  enter()
}

export function toggleExtHub(): void {
  setExtHubOpen(!open())
}

restoreHubAfterReload()
