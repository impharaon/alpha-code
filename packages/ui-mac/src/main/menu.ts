import { app, BrowserWindow, dialog, ipcMain, Menu, shell } from "electron"
import type { MenuItemConstructorOptions } from "electron"
import { join } from "node:path"
import { DESKTOP_NATIVE_ENGLISH, type DesktopMenuEntry, type DesktopMenuPlatform, type DesktopMenuRole, type DesktopNativeKey } from "../shared/desktop-menu-contract"

import { codepuppyDesktopMenu } from "../shared/desktop-menu-policy"
import { UPDATER_ENABLED } from "./constants"
import { runDesktopMenuAction } from "./desktop-menu-actions"
import { menuPlatform } from "./platform"
import type { DbMenuActions } from "./db-safety-boot"
import type { DataClearAction } from "./data-clear-boot"

type Deps = {
  trigger: (id: string) => void
  checkForUpdates: () => void
  relaunch: () => void
  data?: DbMenuActions
  dataClear?: DataClearAction
}

// REQ-076 T2(阻断①):原「非 darwin 直接 return」使 Windows 无任何应用菜单,「数据」菜单
// (DB 备份/清除/卸载说明)不可达。现按 seam 的 menuPlatform 双平台构建(上游 desktop-menu
// 模型原生带 windows 可见性与加速键);linux 不发布,维持不建。
export function createMenu(deps: Deps) {
  const target = menuPlatform()
  if (!target) return

  // REQ-126 AC7(#658):发布面来自 `shared/desktop-menu-policy`,不再直接铺开上游 DESKTOP_MENU ——
  // 随上游叶退役的命令必须显式处置(承接或退休),退休项在那里剔除,渲染进程的运行时闸门按同一份
  // 发布面逐个要求「真注册且可触发」。平台可见性过滤已在策略里做过,这里不再重复。
  const template: MenuItemConstructorOptions[] = codepuppyDesktopMenu(target).map((menu) => {
    if (menu.role) return roleItem(menu.role, menu.labelKey)
    // 上游 e11dbd020 起菜单项只带 labelKey;展示名取 NATIVE_CHINESE(I-22),缺一条才回落上游英文表。渲染进程的
    // onNativeTranslations → 主进程 bundle 那条本地化通道本次未接(main 无 i18n,ADR-022 先例)。
    return {
      label: nativeLabel(menu.labelKey),
      submenu: menu.items?.map((entry) => nativeItem(entry, deps, target)),
    }
  })

  // S17 T3(B14①②):alpha 自有「数据」菜单 —— DB 手动备份/导出入口(设计
  // dev 态置灰(分支后缀库,备错目标风险>收益);
  // 文案中文硬编码(main 无 i18n,ADR-022 先例)。S23(C16):清除数据入口同屏(B14 验收④)。
  if (deps.data) {
    const data = deps.data
    const submenu: MenuItemConstructorOptions[] = [
      { label: "立即备份会话数据库", enabled: data.enabled, click: () => data.backupNow() },
      { label: "导出会话数据库…", enabled: data.enabled, click: () => data.exportDb() },
      { type: "separator" },
      { label: "打开备份文件夹", click: () => data.openBackups() },
    ]
    if (deps.dataClear) {
      const dataClear = deps.dataClear
      submenu.push(
        { type: "separator" },
        { label: "清除数据…", click: () => dataClear.clearData() },
        {
          label: "卸载与数据残留说明",
          click: () => shell.openExternal("https://github.com/impharaon/alpha-code/blob/alpha/docs/runbooks/uninstall.md"),
        },
      )
    }
    template.push({ label: "数据", submenu })
  }

  // REQ-076 T2:Windows 上 app.setAboutPanelOptions 是 no-op(About 面板仅 mac/linux)——
  // 「关于 + 开源声明(B15 NOTICE)」改由「帮助」菜单承载(ADR-026 §5 诚实呈现)。
  if (target === "windows") {
    template.push({
      label: "帮助",
      submenu: [
        { label: "关于 Code Puppy", click: () => showAboutDialog() },
        { label: "开源声明(NOTICE)", click: () => void shell.openPath(noticePath()) },
      ],
    })
  }

  const menu = Menu.buildFromTemplate(template)
  Menu.setApplicationMenu(menu)

  // win32 主窗为 frameless(titleBarOverlay,windows.ts)→ 原生菜单栏不显示,但应用菜单的
  // 加速键仍全局生效。可见入口 = renderer 顶栏按钮经本通道弹原生菜单(按钮属 win32 UI,
  // 无法在 mac 上视觉核验 → 随 REQ-076 真机批落地;通道先就位,幂等注册防 respawn 重复)。
  if (target === "windows") {
    ipcMain.removeHandler("popup-app-menu")
    ipcMain.handle("popup-app-menu", () => {
      const win = BrowserWindow.getFocusedWindow() ?? BrowserWindow.getAllWindows()[0]
      if (win) menu.popup({ window: win })
    })
  }
}

function noticePath() {
  // 打包态:extraResources 落 <resources>/NOTICE.txt(electron-builder.config.ts,B15);
  // dev:包根 resources/NOTICE.txt。
  return app.isPackaged ? join(process.resourcesPath, "NOTICE.txt") : join(app.getAppPath(), "resources", "NOTICE.txt")
}

function showAboutDialog() {
  void dialog.showMessageBox({
    type: "info",
    title: "关于 Code Puppy",
    message: `Code Puppy ${app.getVersion()}`,
    detail: "© 2025 opencode (MIT). Code Puppy fork build.\n完整许可与归属见「帮助 → 开源声明(NOTICE)」。",
  })
}

// UX-10 / I-22:系统菜单的标题与条目一律写中文(main 无 i18n,同「数据」菜单);「检查更新」的结果由窗口里的中文更新条就地给出。
// 帮助菜单的文档与论坛仍指向上游站点,名字照实写「OpenCode 文档」。
const NATIVE_CHINESE: Partial<Record<DesktopNativeKey, string>> = {
  "desktop.menu.app": "Code Puppy",
  "desktop.menu.file": "文件",
  "desktop.menu.edit": "编辑",
  "desktop.menu.view": "显示",
  "desktop.menu.go": "前往",
  "desktop.menu.window": "窗口",
  "desktop.menu.help": "帮助",
  "desktop.menu.checkForUpdates": "检查更新…",
  "desktop.menu.settings": "设置…",
  "desktop.menu.reloadWebview": "重新载入页面",
  "desktop.menu.restart": "重新启动",
  "desktop.menu.exportLogs": "导出日志…",
  "desktop.menu.newSession": "新对话",
  "desktop.menu.openProject": "打开项目…",
  "desktop.menu.newWindow": "新建窗口",
  "desktop.menu.closeWindow": "关闭窗口",
  "desktop.menu.undo": "撤销",
  "desktop.menu.redo": "重做",
  "desktop.menu.cut": "剪切",
  "desktop.menu.copy": "复制",
  "desktop.menu.paste": "粘贴",
  "desktop.menu.delete": "删除",
  "desktop.menu.selectAll": "全选",
  "desktop.menu.toggleSidebar": "显示 / 隐藏侧边栏",
  "desktop.menu.toggleTerminal": "显示 / 隐藏终端",
  "desktop.menu.toggleFileTree": "显示 / 隐藏文件树",
  "desktop.menu.reload": "重新载入",
  "desktop.menu.toggleDeveloperTools": "开发者工具",
  "desktop.menu.actualSize": "实际大小",
  "desktop.menu.zoomIn": "放大",
  "desktop.menu.zoomOut": "缩小",
  "desktop.menu.toggleFullScreen": "进入 / 退出全屏",
  "desktop.menu.back": "后退",
  "desktop.menu.forward": "前进",
  "desktop.menu.previousSession": "上一个对话",
  "desktop.menu.nextSession": "下一个对话",
  "desktop.menu.previousProject": "上一个项目",
  "desktop.menu.nextProject": "下一个项目",
  "desktop.menu.minimize": "最小化",
  "desktop.menu.maximize": "最大化",
  "desktop.menu.documentation": "OpenCode 文档",
  "desktop.menu.supportForum": "支持论坛",
  "desktop.menu.shareFeedback": "提交建议",
  "desktop.menu.reportBug": "报告问题",
}

/** 系统菜单里一个 labelKey 的展示名:中文表优先,缺一条才回落上游英文表。 */
export function nativeLabel(key: DesktopNativeKey): string {
  return NATIVE_CHINESE[key] ?? DESKTOP_NATIVE_ENGLISH[key]
}

function nativeItem(entry: DesktopMenuEntry, deps: Deps, target: DesktopMenuPlatform): MenuItemConstructorOptions {
  if (entry.type === "separator") return { type: "separator" }
  if (entry.role) return roleItem(entry.role, entry.labelKey)

  const item: MenuItemConstructorOptions = {
    label: entry.labelKey ? nativeLabel(entry.labelKey) : undefined,
    accelerator: entry.accelerator?.[target],
    enabled: entry.enabled === "updater" ? UPDATER_ENABLED : undefined,
  }

  if (entry.command) {
    const command = entry.command
    item.click = () => deps.trigger(command)
  }
  if (entry.action) {
    const action = entry.action
    item.click = () =>
      runDesktopMenuAction(BrowserWindow.getFocusedWindow(), action, {
        checkForUpdates: deps.checkForUpdates,
        relaunch: deps.relaunch,
      })
  }
  if (entry.href) {
    const href = entry.href
    item.click = () => shell.openExternal(href)
  }

  return item
}

// REQ-139(#1178):Electron 的 about / hide / quit 三个角色在 label 缺省时**直接用 `app.name`**。
// `app.name` 是 Electron 应用名(main/index.ts 的 APP_NAMES:Code Puppy / Code Puppy Beta / Code Puppy Dev),
// 它同时决定 macOS 钥匙串条目名 "<应用名> Safe Storage",只能随钥匙串改名迁移一起改(#1571),不为菜单文案动。
// 身份名与显示名是两个旋钮,这里只拧显示名那个:给这三个角色显式 label,渠道后缀不进菜单。
// I-22:Electron 角色的缺省文案是英文;没有 labelKey 的角色在这里写中文,带 labelKey 的(撤销 / 拷贝 / 缩放 …)取中文表。
const ROLE_LABELS: Partial<Record<DesktopMenuRole, string>> = {
  about: "关于 Code Puppy",
  hide: "隐藏 Code Puppy",
  hideOthers: "隐藏其他",
  unhide: "全部显示",
  quit: "退出 Code Puppy",
}

function roleItem(role: DesktopMenuRole, labelKey?: DesktopNativeKey): MenuItemConstructorOptions {
  const item: MenuItemConstructorOptions = { role: role as NonNullable<MenuItemConstructorOptions["role"]> }
  const label = ROLE_LABELS[role] ?? (labelKey ? nativeLabel(labelKey) : undefined)
  if (label) item.label = label
  return item
}
