import * as fs from "node:fs"
import * as path from "node:path"
import { app, dialog, net } from "electron"
import pkg from "electron-updater"
import releaseTrust from "../../../../docs/contracts/desktop-release-manifest.trust.json"
import { resolveEndpoints } from "./codepuppy-endpoints"
import { UPDATER_ENABLED } from "./constants"
import {
  getCodePuppyEnvironment,
  parseAppUpdateYml,
  UPDATE_FEED_HOSTS,
  UPDATE_FEED_OWNER,
  UPDATE_FEED_REPO,
  verifyUpdaterFeed,
  type AppEnvironment,
  type PackagedFeed,
} from "./codepuppy-environment"
import { createUpdaterController, feedHostBackend, type UpdaterReadyRecord } from "./updater-controller"
import { getLogger } from "./logging"
import { getStore } from "./store"
import { UPDATER_STORE } from "./store-keys"
import { windowClose } from "./window-close"
import { verifyReleaseManifestBytes } from "./release-manifest"

const { autoUpdater } = pkg
const key = "ready"

// REQ-098 T4:构建发布 channel 的落盘真相 = electron-builder 写进包内的 app-update.yml。缺文件
// (本地 dir 构建无 publish 元数据)→ null,只核运行时映射(electron-updater 检查时自会失败)。
function readPackagedFeed(): PackagedFeed | null {
  if (!app.isPackaged) return null
  try {
    const file = path.join(process.resourcesPath, "app-update.yml")
    if (!fs.existsSync(file)) return null
    return parseAppUpdateYml(fs.readFileSync(file, "utf8"))
  } catch {
    return null
  }
}

function readyRecord(value: unknown): UpdaterReadyRecord | undefined {
  if (!value || typeof value !== "object" || !("version" in value) || typeof value.version !== "string") return
  return { version: value.version }
}

type LegacyRead = { record: UpdaterReadyRecord } | { discarded: "unreadable" | "invalid-shape" | "invalid-version" } | undefined

/**
 * [#1559] 旧版物理更新记录(键同为 `ready`)。没有文件、或文件里没有 `ready`(旧版清过记录后的空存储)⇒ undefined;
 * 读不出、形状不对、版本号不是更新器比较得了的 SemVer ⇒ 坏记录,交回原因,不迁移。
 */
function readLegacyRecord(file: string, comparable: (version: string) => boolean): LegacyRead {
  if (!fs.existsSync(file)) return
  let document: unknown
  try {
    document = JSON.parse(fs.readFileSync(file, "utf8"))
  } catch {
    return { discarded: "unreadable" }
  }
  if (!document || typeof document !== "object" || Array.isArray(document)) return { discarded: "invalid-shape" }
  if (!(key in document)) return
  const record = readyRecord((document as Record<string, unknown>)[key])
  if (!record) return { discarded: "invalid-shape" }
  if (!comparable(record.version)) return { discarded: "invalid-version" }
  return { record }
}

/** 删不掉不影响启动,下次读取再删。 */
function removeLegacyRecord(file: string) {
  try {
    fs.rmSync(file, { force: true })
  } catch {
    // 留给下一次启动。
  }
}

export function setupAutoUpdater(stop: () => Promise<void>) {
  const logger = getLogger()
  const envInfo = getCodePuppyEnvironment()
  // No production Windows build is formally Authenticode-certified yet (#1855).
  // Keep this closed until certification supplies a verified installed-build signing fact.
  const manualWindows = app.isPackaged && process.platform === "win32" && envInfo.environment === "prod"
  autoUpdater.logger = logger
  // REQ-098 T4:feed channel 由唯一环境映射派生(prod→latest=stable feed;beta→beta=preview feed,
  // 维持 ADR-012 休眠语义 —— 机制对齐、不启用发布,#232 拍板 B;dev 不启用 updater,UPDATER_ENABLED)。
  autoUpdater.channel = envInfo.updaterFeedChannel ?? "latest"
  // beta 的 preview feed 以 GitHub pre-release 承载 —— 仅 beta 环境放行 prerelease。
  autoUpdater.allowPrerelease = envInfo.environment === "beta"
  // B9:关降级(上游 desktop 模式遗留 true——它要跨 dev/beta/prod 渠道切换;alpha 单 prod 渠道
  // 无此需求)。开着 = 降级攻击面:feed 被替换/重放旧版可把用户打回含已修漏洞的版本。要装旧版的
  // 逃生口 = 手动下载 GitHub Release 的 dmg(有签名+公证),不走自动更新。
  autoUpdater.allowDowngrade = false
  autoUpdater.autoDownload = false
  autoUpdater.autoInstallOnAppQuit = false

  // REQ-098 T4(AC#2 loud-fail):构建发布 channel / 运行时检查 channel / 环境映射三侧一致性校验。
  // 错误映射(如 beta 构建配了 latest feed、feed 指向非自有仓)→ 启动即显式报错并禁用 updater ——
  // 绝不带错 feed 去 update-check(拉错 feed = 降级/换发行线攻击面)。
  let enabled = UPDATER_ENABLED
  if (enabled) {
    const verdict = verifyUpdaterFeed({
      environment: envInfo.environment,
      runtimeChannel: autoUpdater.channel,
      packaged: readPackagedFeed(),
    })
    if (!verdict.ok) {
      enabled = false
      logger.error("REQ-098: updater feed mapping INVALID — updater disabled (loud-fail)", { reason: verdict.reason })
      dialog.showErrorBox(
        "更新通道配置错误",
        `此构建的更新通道映射不一致,自动更新已禁用:\n${verdict.reason}\n请从官方渠道重新下载安装包。`,
      )
    }
  }

  logger.log("auto updater configured", {
    environment: envInfo.environment,
    channel: autoUpdater.channel,
    enabled,
    allowPrerelease: autoUpdater.allowPrerelease,
    allowDowngrade: autoUpdater.allowDowngrade,
    currentVersion: app.getVersion(),
  })

  const store = getStore(UPDATER_STORE)
  // 与 isNewer 同一把尺子:electron-updater 自己的 SemVer 比较不了的版本号(会在恢复判定里抛错、中断启动检查)就是坏记录。
  const comparable = (version: string) => {
    try {
      autoUpdater.currentVersion.compare(version)
      return true
    } catch {
      return false
    }
  }
  let feedHost: string = UPDATE_FEED_HOSTS[0]
  // DESIGN-domestic-cloud-connectivity §4.6:每次检查先经香港转发入口、再 github.com;经转发下载失败时同一轮改走直连一次。
  const feeds = feedHostBackend({
    updater: {
      setFeedURL: (options) => {
        feedHost = options.host
        autoUpdater.setFeedURL(options)
      },
      async checkForUpdates() {
        const result = await autoUpdater.checkForUpdates()
        // Also runs on the direct-host recheck after a relayed download fails.
        if (result?.isUpdateAvailable) await verifyUpdateManifest(result.updateInfo, feedHost, envInfo.environment)
        return result
      },
      downloadUpdate: () => autoUpdater.downloadUpdate(),
    },
    log: (message, data) => logger.log(message, data),
  })
  return createUpdaterController({
    enabled,
    // An old ready record must not expose an install path on uncertified Windows: it is still judged and logged, never restored as ready.
    restorable: !manualWindows,
    currentVersion: app.getVersion(),
    backend: {
      checkForUpdates: () => {
        if (manualWindows)
          throw new Error(
            `此 Windows 版本尚未通过正式代码签名，已停用自动更新。请前往 ${resolveEndpoints().web}/download 核对版本并手动下载安装。`,
          )
        return feeds.checkForUpdates()
      },
      downloadUpdate: feeds.downloadUpdate,
      quitAndInstall: () => {
        // #1753:quitAndInstall 先逐个关窗、再 app.quit();不先标记,macOS 上关窗会被拦成隐藏而装不上。
        windowClose.markQuitting()
        autoUpdater.quitAndInstall()
      },
      // [ac#1559] 用更新器自己的 currentVersion(SemVer)判新旧 —— 与它判「有无可用更新」同一把尺子。
      isNewer: (version) => autoUpdater.currentVersion.compare(version) < 0,
    },
    persistence: {
      get() {
        // [#1559] 旧版物理存储(userData 根下的同名文件)只读不写:读出即移进当代位置并删掉,判定与决策日志只在恢复控制器。
        // 当代记录已在时,旧文件是上次在两步之间中断的残留,同样删掉。坏的旧记录不迁,删掉并留一条丢弃日志。
        // 未获正式签名的 Windows 也走这里(旧文件不留),记录由控制器判定但不恢复成可安装(restorable)。
        const legacy = path.join(app.getPath("userData"), UPDATER_STORE)
        const current = readyRecord(store.get(key))
        if (current) {
          removeLegacyRecord(legacy)
          return current
        }
        const read = readLegacyRecord(legacy, comparable)
        if (read && "discarded" in read) logger.log("updater legacy record discarded", { reason: read.discarded })
        const migrated = read && "record" in read ? read.record : undefined
        if (migrated) store.set(key, migrated)
        removeLegacyRecord(legacy)
        return migrated
      },
      set: (value) => store.set(key, value),
      clear: () => store.delete(key),
    },
    stop,
    log: (message, data) => logger.log(message, data),
  })
}

async function verifyUpdateManifest(
  info: NonNullable<Awaited<ReturnType<typeof autoUpdater.checkForUpdates>>>["updateInfo"],
  host: string,
  channel: AppEnvironment,
) {
  // Use electron-updater's own SemVer comparator, including prerelease ordering.
  if (autoUpdater.currentVersion.compare(info.version) >= 0) throw new Error("更新版本必须高于当前版本。")
  const base = `https://${host}/${UPDATE_FEED_OWNER}/${UPDATE_FEED_REPO}/releases/download/v${encodeURIComponent(info.version)}/codepuppy-release-manifest.json`
  const [body, signature] = await Promise.all([net.fetch(base), net.fetch(`${base}.sig`)])
  if (!body.ok || !signature.ok) throw new Error("无法取得已签名的发行清单，已停止更新。")
  const verified = verifyReleaseManifestBytes(
    Buffer.from(await body.arrayBuffer()),
    await signature.text(),
    releaseTrust,
  )
  if (!verified.ok) throw new Error(`发行清单验证失败，已停止更新：${verified.error}`)
  const manifest = verified.manifest
  if (manifest.channel !== channel) throw new Error("发行清单的更新通道不匹配，已停止更新。")
  if (manifest.repo !== "impharaon/alpha-code")
    throw new Error("发行清单的发布仓库不受信任，已停止更新。")
  if (manifest.version !== info.version || manifest.releaseTag !== `v${info.version}`)
    throw new Error("发行清单与更新版本不一致，已停止更新。")
  if (
    !Array.isArray(manifest.artifacts) ||
    !Array.isArray(info.files) ||
    info.files.length === 0 ||
    !info.files.every((file) =>
      manifest.artifacts.some(
        (artifact) =>
          artifact?.platform === process.platform &&
          artifact.kind !== "blockmap" &&
          !artifact.manualDownloadOnly &&
          artifact.filename === file.url &&
          artifact.sha512 === file.sha512 &&
          artifact.size === file.size,
      ),
    )
  )
    throw new Error("更新文件与已签名的发行清单不一致，已停止更新。")
}

export async function showUpdaterDialog(controller: ReturnType<typeof setupAutoUpdater>, alertOnFail: boolean) {
  const state = await controller.check()
  if (state.status === "error") {
    if (!alertOnFail) return
    await dialog.showMessageBox({ type: "error", message: state.message, title: "更新提示" })
    return
  }
  if (state.status === "up-to-date") {
    if (!alertOnFail) return
    await dialog.showMessageBox({ type: "info", message: "You're up to date.", title: "No Updates" })
    return
  }
  if (state.status !== "ready") return

  const response = await dialog.showMessageBox({
    type: "info",
    message: `Update ${state.version} downloaded. Restart now?`,
    title: "Update Ready",
    buttons: ["Restart", "Later"],
    defaultId: 0,
    cancelId: 1,
  })
  if (response.response === 0) await controller.install()
}
