// DESIGN-domestic-cloud-connectivity §4.6(切片二)的**接线**:生产 setupAutoUpdater 交给控制器的检查真的经 feedHostBackend ——
// 第一次 setFeedURL 带香港 GitHub 转发入口,转发检查失败后紧接着 setFeedURL 到 github.com。把 updater.ts 里的
// `checkForUpdates: feeds.checkForUpdates` 换回 `() => autoUpdater.checkForUpdates()`,typecheck 与改道逻辑的单测
// (updater-feed-hosts.test.ts)都照样绿,只有这里红。
//
// 子进程运行(subprocess-cases.test.ts):mock.module("electron") 是进程级的。
// 桩替的是 electron 与 electron-updater 的传输层;环境快照用真的 initCodePuppyEnvironment(打包 + prod)。
// integration 层,受影响 PR / nightly 都跑;manifest 夹具逐字复制自
// alpha-web@d385197dc4bdb7de158780b949b2cd0b716a3d16:contracts/desktop-release-manifest/testvectors/manifest.valid.json。
// 用例只改被测事实并用独立临时钥重签,不读取任何正式私钥。

import { afterAll, beforeEach, expect, mock, test } from "bun:test"
import { createHash, generateKeyPairSync, sign } from "node:crypto"
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { createRequire } from "node:module"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { releaseFile } from "../../../../scripts/native-package/candidate"
import { MANIFEST_FILE, artifact, feedName, writeRelease } from "../../../../scripts/native-package/release"
import { APPLE_TEAM_ID, type ReleaseManifestV1 } from "../../../../scripts/native-package/release-manifest"

const RELAY = "github-hk.codepuppy.cn"
const feeds: { provider: string; owner: string; repo: string; host: string }[] = []
let failingHosts = new Set<string>()
let host: string | undefined
let closeDuringQuitAndInstall: { prevented: boolean } | undefined
let updateAvailable = false
let version = "0.3.0"
let currentVersion = "0.2.7"
let packaged = true
let record: { version: string } | undefined
let downloads = 0
let installs = 0
let failDownload = false
let alterDirectFeed = false
const requests: string[] = []
const logs: { message: string; data?: unknown }[] = []
// app.getPath("userData"):旧版物理更新记录(§4.19)住在它的根下,每个用例自己清。
const userData = mkdtempSync(join(tmpdir(), "updater-wiring-userdata-"))
const dialogs: { message: string }[] = []
const errorBoxes: { title: string; content: string }[] = []
const { SemVer } = createRequire(createRequire(import.meta.url).resolve("electron-updater"))("semver") as {
  SemVer: new (value: string) => { compare(value: string): number }
}
const signer = generateKeyPairSync("ed25519")
const publicKey = signer.publicKey.export({ format: "der", type: "spki" }).toString("base64")
const keyId = createHash("sha256").update(Buffer.from(publicKey, "base64")).digest("hex")
const trust = {
  schema: "codepuppy.release-manifest.trust.v1", sequence: 1, publishedAt: "2026-08-19T00:00:00Z",
  keys: [{ keyId, publicKey, status: "active", notBefore: "2026-01-01T00:00:00Z" }], revokedManifests: [],
}
const sample: ReleaseManifestV1 = await Bun.file(new URL("./testvectors/desktop-release-manifest/manifest.valid.json", import.meta.url)).json()
let manifest = structuredClone(sample)
let body = ""
let signature = ""
let signatureStatus = 200
const files = () => sample.artifacts.map((a: { filename: string; sha512: string; size: number }) => ({
  url: a.filename, sha512: a.sha512, size: a.size,
}))
let feedFiles = files()

function signedManifest() {
  body = JSON.stringify(manifest, null, 2) + "\n"
  signature = sign(null, Buffer.from(body), signer.privateKey).toString("base64")
}

process.env.OPENCODE_CHANNEL = "prod"

function fakeClose() {
  const event = { prevented: false, preventDefault: () => void (event.prevented = true) }
  darwinWindowClose.onClose(
    event,
    { isFullScreen: () => false, setFullScreen() {}, hide() {}, once() {} },
    false,
  )
  return event
}

const autoUpdater = {
  logger: undefined as unknown,
  channel: undefined as string | undefined,
  allowPrerelease: false,
  allowDowngrade: false,
  autoDownload: true,
  autoInstallOnAppQuit: true,
  currentVersion: { compare: (candidate: string) => new SemVer(currentVersion).compare(candidate) },
  setFeedURL(options: { provider: string; owner: string; repo: string; host: string }) {
    feeds.push({ ...options })
    host = options.host
  },
  async checkForUpdates() {
    if (!host || failingHosts.has(host)) throw new Error(`net::ERR_CONNECTION_REFUSED ${host}`)
    return updateAvailable
      ? { isUpdateAvailable: true, updateInfo: { version, files: alterDirectFeed && host === "github.com" ? [{ ...feedFiles[0], sha512: "tampered" }] : feedFiles } }
      : { isUpdateAvailable: false, updateInfo: { version: currentVersion } }
  },
  async downloadUpdate() {
    downloads++
    if (failDownload && host === RELAY) throw new Error("relay download failed")
    return []
  },
  quitAndInstall() {
    installs++
    // electron-updater 的 quitAndInstall 先逐个关窗再 app.quit():记下此刻一次关窗会不会被拦成隐藏。
    closeDuringQuitAndInstall = fakeClose()
  },
}

mock.module("electron", () => {
  const electron = {
    app: { get isPackaged() { return packaged }, getVersion: () => currentVersion, getPath: () => userData },
    dialog: { showErrorBox(title: string, content: string) { errorBoxes.push({ title, content }) }, showMessageBox: async (options: { message: string }) => { dialogs.push(options); return { response: 1 } } },
    net: { async fetch(url: string) {
      requests.push(url)
      return url.endsWith(".sig") ? new Response(signature, { status: signatureStatus }) : new Response(body)
    } },
  }
  return { ...electron, default: electron }
})
mock.module("electron-updater", () => ({ default: { autoUpdater }, autoUpdater }))
// #1753:updater.ts 用的 windowClose 单例按进程平台建;这里换成 darwin 实例,用例才与跑测试的平台无关。
const windowCloseModule = await import("./window-close")
const darwinWindowClose = windowCloseModule.createWindowClose("darwin")
mock.module("./window-close", () => ({ ...windowCloseModule, windowClose: darwinWindowClose }))
// constants.ts computes UPDATER_ENABLED once from app.isPackaged at import; re-mock it with `packaged` so the unpackaged
// case takes the real disabled path instead of the feed-mapping error dialog.
function setPackaged(value: boolean) {
  packaged = value
  mock.module("./constants", () => ({ CHANNEL: "prod", UPDATER_ENABLED: value }))
}
setPackaged(true)
mock.module("./logging", () => ({
  getLogger: () => ({
    log(message: string, data?: unknown) {
      logs.push({ message, data })
    },
    warn() {},
    error() {},
  }),
}))
mock.module("./store", () => ({ getStore: () => ({ get: () => record, set(_key: string, value: { version: string }) { record = value }, delete() { record = undefined } }) }))
mock.module("../../../../docs/contracts/desktop-release-manifest.trust.json", () => ({ default: trust }))

const appData = mkdtempSync(join(tmpdir(), "updater-wiring-"))
const { initCodePuppyEnvironment, __resetCodePuppyEnvironmentForTests } = await import("../../../ext/host/main/codepuppy-environment")
initCodePuppyEnvironment({ userDataPath: appData + "/userData", isPackaged: true, channel: "prod", appDataDir: appData, env: {} })
const { setupAutoUpdater } = await import("./updater")
const legacyFile = () => join(userData, "opencode.updater")
const restoreDecisions = () => logs.filter((entry) => entry.message === "updater restore decision").map((entry) => entry.data)
const discards = () => logs.filter((entry) => entry.message === "updater legacy record discarded").map((entry) => entry.data)

afterAll(() => {
  rmSync(appData, { recursive: true, force: true })
  rmSync(userData, { recursive: true, force: true })
})
beforeEach(() => {
  logs.length = 0
  rmSync(legacyFile(), { force: true })
  feeds.length = 0
  host = undefined
  failingHosts = new Set()
  updateAvailable = false
  version = "0.3.0"
  currentVersion = "0.2.7"
  setPackaged(true)
  record = undefined
  downloads = 0
  installs = 0
  failDownload = false
  alterDirectFeed = false
  requests.length = 0
  dialogs.length = 0
  errorBoxes.length = 0
  signatureStatus = 200
  Object.defineProperty(process, "platform", { value: "darwin", configurable: true })
  __resetCodePuppyEnvironmentForTests()
  initCodePuppyEnvironment({ userDataPath: appData + "/userData", isPackaged: true, channel: "prod", appDataDir: appData, env: {} })
  feedFiles = files()
  manifest = { ...structuredClone(sample), keyId, version, releaseTag: `v${version}`, repo: "impharaon/alpha-code" }
  manifest.updater.feeds.forEach((feed) => { feed.version = version })
  signedManifest()
})

test("生产 setupAutoUpdater:第一次 setFeedURL 带香港转发入口;转发检查失败后 setFeedURL 到 github.com", async () => {
  failingHosts = new Set([RELAY])
  const controller = setupAutoUpdater(async () => {})
  expect(await controller.check()).toEqual({ status: "up-to-date" })
  expect(feeds.map((feed) => feed.host)).toEqual([RELAY, "github.com"])
  expect(feeds.every((feed) => feed.provider === "github" && feed.owner === "impharaon" && feed.repo === "alpha-code")).toBe(true)
  expect(autoUpdater.channel).toBe("latest")
  expect(autoUpdater.allowDowngrade).toBe(false)
})

test("控制组:转发入口答得了检查 ⇒ 只设过转发主机", async () => {
  const controller = setupAutoUpdater(async () => {})
  expect(await controller.check()).toEqual({ status: "up-to-date" })
  expect(feeds.map((feed) => feed.host)).toEqual([RELAY])
})

test("#1753 更新「重启并安装」:quitAndInstall 逐个关窗时,macOS 的关窗不再被拦成隐藏", async () => {
  updateAvailable = true
  expect(fakeClose().prevented).toBe(true) // 对照:退出开始前,关窗确实被拦
  const controller = setupAutoUpdater(async () => {})
  expect((await controller.check()).status).toBe("ready")
  await controller.install()
  expect(closeDuringQuitAndInstall?.prevented).toBe(false)
})

test("签名发行清单:允许已批准的仓库,验签后才下载", async () => {
  updateAvailable = true
  manifest.repo = "impharaon/alpha-code"
  signedManifest()
  const controller = setupAutoUpdater(async () => {})
  expect(await controller.check()).toEqual({ status: "ready", version })
  expect(downloads).toBe(1)
  expect(requests).toContain(`https://${RELAY}/impharaon/alpha-code/releases/download/v${version}/codepuppy-release-manifest.json`)
  expect(requests).toContain(`https://${RELAY}/impharaon/alpha-code/releases/download/v${version}/codepuppy-release-manifest.json.sig`)
  await controller.install()
  expect(installs).toBe(1)
})

test.each(["unsigned", "missing-signature", "tampered", "unknown-key", "beta", "dev", "downgrade", "equal", "foreign-repo", "legacy-repo", "version-mismatch", "invalid-version", "feed-digest", "feed-size", "feed-url", "missing-files", "manual-only", "blockmap"])(
  "签名发行清单拒绝 %s,不下载也不安装", async (bad) => {
    updateAvailable = true
    if (bad === "beta" || bad === "dev") manifest.channel = bad
    if (bad === "foreign-repo") manifest.repo = "foreign/alpha-code"
    if (bad === "legacy-repo") manifest.repo = "jinjunnn/alpha-code"
    if (bad === "version-mismatch") manifest.version = "0.4.0"
    if (bad === "unknown-key") manifest.keyId = "f".repeat(64)
    if (bad === "downgrade") version = manifest.version = "0.2.6"
    if (bad === "equal") version = manifest.version = currentVersion
    if (bad === "invalid-version") version = manifest.version = "not-semver"
    // The feed still lists this artifact, but the signed manifest says it is not an updater payload.
    if (bad === "manual-only") manifest.artifacts[0].manualDownloadOnly = true
    if (bad === "blockmap") manifest.artifacts[0].kind = "blockmap"
    manifest.releaseTag = `v${manifest.version}`
    signedManifest()
    if (bad === "unsigned") signature = ""
    if (bad === "missing-signature") signatureStatus = 404
    if (bad === "tampered") body = body.replace('"channel": "prod"', '"channel": "beta"')
    if (bad === "feed-digest") feedFiles[0].sha512 = "tampered"
    if (bad === "feed-size") feedFiles[0].size++
    if (bad === "feed-url") feedFiles[0].url = "https://foreign.invalid/installer.zip"
    if (bad === "missing-files") feedFiles = []
    const controller = setupAutoUpdater(async () => {})
    expect((await controller.check()).status).toBe("error")
    await expect(controller.install()).rejects.toThrow()
    expect(downloads).toBe(0)
    expect(installs).toBe(0)
    expect(record).toBeUndefined()
  },
)

// 原地替换(机主 2026-12-24):已装的 0.3.10 由自己的更新器换成原生端 0.4.0。发行文件由原生出包脚本写,验它的是这个客户端自己的代码。
test("原生端 0.4.0 的发行文件:已装的 0.3.10 验得过并下载;更新源里的文件差一个字节就拒绝", async () => {
  const out = mkdtempSync(join(tmpdir(), "native-release-"))
  try {
    ;[currentVersion, version, updateAvailable] = ["0.3.10", "0.4.0", true]
    const made = (name: string, kind: "installer" | "updater-archive") => {
      writeFileSync(join(out, name), `the bytes of ${name}`)
      return artifact(join(out, name), "darwin", "arm64", kind)
    }
    writeRelease({
      out, channel: "prod", version, publishedAt: "2026-12-24T00:00:00.000Z",
      artifacts: [made(releaseFile("dmg"), "installer"), made(releaseFile("zip"), "updater-archive")],
      sbom: JSON.stringify({ components: [{}] }),
      macSigning: { signed: true, identity: "Developer ID Application", teamId: APPLE_TEAM_ID, notarized: true, stapled: true },
      privateKey: signer.privateKey.export({ type: "pkcs8", format: "pem" }) as string,
    })
    const read = (name: string) => readFileSync(join(out, name), "utf8")
    ;[body, signature] = [read(MANIFEST_FILE), read(`${MANIFEST_FILE}.sig`)]
    const feed = feedName("prod", "darwin")
    expect(feed).toBe("latest-mac.yml")
    const { parseUpdateInfo } = createRequire(import.meta.url)("electron-updater/out/providers/Provider")
    feedFiles = parseUpdateInfo(read(feed), feed, new URL(`https://${RELAY}/${feed}`)).files
    expect(feedFiles.map((file) => file.url)).toContain("codepuppy-mac-arm64.zip")
    expect(await setupAutoUpdater(async () => {}).check()).toEqual({ status: "ready", version: "0.4.0" })
    expect(downloads).toBe(1)
    feedFiles[0].size++
    expect((await setupAutoUpdater(async () => {}).check()).status).toBe("error")
    expect(downloads).toBe(1)
  } finally {
    rmSync(out, { recursive: true, force: true })
  }
})

test("下载改走直连后重验清单与 feed:相同版本的另一份摘要也拒绝", async () => {
  updateAvailable = true
  failDownload = true
  alterDirectFeed = true
  const controller = setupAutoUpdater(async () => {})
  expect((await controller.check()).status).toBe("error")
  expect(downloads).toBe(1)
  expect(installs).toBe(0)
})

test("恢复的 ready 不能绕过签名校验", async () => {
  record = { version }
  updateAvailable = true
  signature = ""
  const controller = setupAutoUpdater(async () => {})
  expect((await controller.start()).status).toBe("ready")
  await controller.install()
  expect(controller.getState().status).toBe("error")
  expect(downloads).toBe(0)
  expect(installs).toBe(0)
})

test("生产 Windows 未获正式签名:启动/检查/安装均不下载执行,手动检查显示所选环境的下载地址", async () => {
  Object.defineProperty(process, "platform", { value: "win32", configurable: true })
  updateAvailable = true
  record = { version }
  const previousWeb = process.env.CODEPUPPY_WEB_URL
  try {
    for (const web of ["https://codepuppy.cn", "https://staging-web.test", "http://localhost:3000"]) {
      process.env.CODEPUPPY_WEB_URL = web
      const controller = setupAutoUpdater(async () => {})
      const state = await controller.start()
      expect(state.status).toBe("error")
      if (state.status !== "error") throw new Error("manual guidance missing")
      expect(state.message).toContain(`${web}/download`)
      expect(state.message).toContain("手动")
      // 用户手动检查:同一句指引落在窗口里的更新条(error 状态的 message),不弹系统对话框(UX-10)。
      const manual = await controller.check()
      expect(manual.status === "error" ? manual.message : "").toContain(`${web}/download`)
      expect(dialogs).toEqual([])
      await expect(controller.install()).rejects.toThrow()
      expect(feeds).toEqual([])
      expect(downloads).toBe(0)
      expect(installs).toBe(0)
      expect(autoUpdater.autoDownload).toBe(false)
      expect(autoUpdater.autoInstallOnAppQuit).toBe(false)
    }
  } finally {
    if (previousWeb === undefined) delete process.env.CODEPUPPY_WEB_URL
    else process.env.CODEPUPPY_WEB_URL = previousWeb
  }
})

test("未打包 Windows 开发 harness 保持 disabled,不误套生产手动下载保护", async () => {
  Object.defineProperty(process, "platform", { value: "win32", configurable: true })
  setPackaged(false)
  __resetCodePuppyEnvironmentForTests()
  initCodePuppyEnvironment({ userDataPath: appData + "/userData", isPackaged: false, channel: "prod", appDataDir: appData, env: {} })
  const controller = setupAutoUpdater(async () => {})
  expect(await controller.check()).toEqual({ status: "disabled" })
  expect(feeds).toHaveLength(0)
  expect(errorBoxes).toEqual([])
})

// ── DESIGN-v033-shell-layout-a11y §4.19(`#1559`):旧版更新记录交给更新器判定并留日志 ────────────────────────
// 旧版物理存储是 userData 根下的 `opencode.updater`(键 `ready`)。生产 setupAutoUpdater 的 persistence 读到它就先写进当代位置、
// 随即删旧文件,判定与决策日志仍只在恢复控制器(isNewer + 「updater restore decision」)。三个分支都不留旧文件;
// 读不出或形状不对就当没有,同样删掉。改回「persistence 只读当代记录」⇒ 下面每一条都红。

test("§4.19 旧记录比当前新 ⇒ 移进当代位置并删旧文件,恢复成就绪,留一条同形的决策日志", async () => {
  writeFileSync(legacyFile(), JSON.stringify({ ready: { version: "0.3.0" } }))
  const controller = setupAutoUpdater(async () => {})
  expect(await controller.start()).toEqual({ status: "ready", version: "0.3.0" })
  expect(record).toEqual({ version: "0.3.0" })
  expect(existsSync(legacyFile())).toBe(false)
  expect(restoreDecisions()).toEqual([{ version: "0.3.0", currentVersion: "0.2.7", decision: "restore-ready" }])
})

test("§4.19 旧记录不新于当前 ⇒ 清掉当代记录、删旧文件、照常检查,留 clear-not-newer 日志", async () => {
  writeFileSync(legacyFile(), JSON.stringify({ ready: { version: "0.2.5" } }))
  const controller = setupAutoUpdater(async () => {})
  expect(await controller.start()).toEqual({ status: "up-to-date" })
  expect(record).toBeUndefined()
  expect(existsSync(legacyFile())).toBe(false)
  expect(restoreDecisions()).toEqual([{ version: "0.2.5", currentVersion: "0.2.7", decision: "clear-not-newer" }])
})

test("§4.19 更新停用时旧记录比当前新 ⇒ 保留当代记录、删旧文件,留 keep-disabled 日志", async () => {
  setPackaged(false)
  __resetCodePuppyEnvironmentForTests()
  initCodePuppyEnvironment({ userDataPath: appData + "/userData", isPackaged: false, channel: "prod", appDataDir: appData, env: {} })
  writeFileSync(legacyFile(), JSON.stringify({ ready: { version: "0.3.1" } }))
  const controller = setupAutoUpdater(async () => {})
  expect(await controller.start()).toEqual({ status: "disabled" })
  expect(record).toEqual({ version: "0.3.1" })
  expect(existsSync(legacyFile())).toBe(false)
  expect(restoreDecisions()).toEqual([{ version: "0.3.1", currentVersion: "0.2.7", decision: "keep-disabled" }])
})

// 版本号不是 SemVer 也算坏记录(R1 Major):不能先迁进当代位置、再让 isNewer 在 start() 里抛错中断启动检查。
test.each([
  ["{not json", "unreadable"],
  [JSON.stringify({ ready: { version: 7 } }), "invalid-shape"],
  [JSON.stringify({ ready: { version: "invalid" } }), "invalid-version"],
])("§4.19 旧文件读不出、形状不对或版本号不是 SemVer(%s)⇒ 当作没有、照样删掉、照常检查,不出决策,留一条丢弃日志", async (bad, reason) => {
  writeFileSync(legacyFile(), bad)
  const controller = setupAutoUpdater(async () => {})
  expect(await controller.start()).toEqual({ status: "up-to-date" })
  expect(record).toBeUndefined()
  expect(existsSync(legacyFile())).toBe(false)
  expect(restoreDecisions()).toEqual([])
  expect(discards()).toEqual([{ reason }])
})

test("§4.19 旧文件在但没有 ready 记录(旧版清过记录后的空存储)⇒ 删掉,不算坏记录,不出任何日志", async () => {
  writeFileSync(legacyFile(), JSON.stringify({}))
  const controller = setupAutoUpdater(async () => {})
  expect(await controller.start()).toEqual({ status: "up-to-date" })
  expect(existsSync(legacyFile())).toBe(false)
  expect(restoreDecisions()).toEqual([])
  expect(discards()).toEqual([])
})

// 未获正式签名的生产 Windows 同样清理旧文件并留同形的决策日志(R1 Minor);记录不恢复成就绪,安装路径照旧不出现。
test.each([
  ["0.3.0", { version: "0.3.0" }, "keep-disabled"],
  ["0.2.5", undefined, "clear-not-newer"],
] as const)("§4.19 生产 Windows 手动更新:旧记录 %s ⇒ 删旧文件、留决策日志,启动照旧给手动下载指引,不下载不安装", async (legacy, kept, decision) => {
  Object.defineProperty(process, "platform", { value: "win32", configurable: true })
  updateAvailable = true
  writeFileSync(legacyFile(), JSON.stringify({ ready: { version: legacy } }))
  const controller = setupAutoUpdater(async () => {})
  const state = await controller.start()
  expect(state.status).toBe("error")
  if (state.status !== "error") throw new Error("manual guidance missing")
  expect(state.message).toContain("手动")
  expect(record).toEqual(kept)
  expect(existsSync(legacyFile())).toBe(false)
  expect(restoreDecisions()).toEqual([{ version: legacy, currentVersion: "0.2.7", decision }])
  await expect(controller.install()).rejects.toThrow()
  expect(feeds).toEqual([])
  expect(downloads).toBe(0)
  expect(installs).toBe(0)
})

test("§4.19 当代记录在、旧文件也在(上次在两步之间中断)⇒ 以当代记录为准,顺手删旧文件", async () => {
  record = { version: "0.3.0" }
  writeFileSync(legacyFile(), JSON.stringify({ ready: { version: "0.1.0" } }))
  const controller = setupAutoUpdater(async () => {})
  expect(await controller.start()).toEqual({ status: "ready", version: "0.3.0" })
  expect(record).toEqual({ version: "0.3.0" })
  expect(existsSync(legacyFile())).toBe(false)
  expect(restoreDecisions()).toEqual([{ version: "0.3.0", currentVersion: "0.2.7", decision: "restore-ready" }])
})
