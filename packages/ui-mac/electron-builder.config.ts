import { execFile } from "node:child_process"
import path from "node:path"
import { createRequire } from "node:module"
import { fileURLToPath } from "node:url"
import { promisify } from "node:util"

import { Arch, type Configuration, type MacOsTargetName } from "electron-builder"

import { assertMacTargetArch, resolveMacTargetArch } from "./scripts/target-arch"
import type { DesktopTarget } from "../ext/host/shared/desktop-target"
import { bundledRuntimes } from "./scripts/bundled-runtimes.manifest"
import { bundledResourceMappings, verifyBundledRuntimes } from "./scripts/bundled-runtimes"
import { assertReleaseSource } from "./scripts/release-source"
import { isReleaseBuild } from "./scripts/build-identity"
import { signPackageManagerHelper } from "./scripts/build-package-manager-helper"
import { PACKAGE_MANAGER_HELPER } from "./src/main/package-manager-helper"

// REQ-089 AC3: the OS protocol list has exactly one source. The installer metadata that makes a
// cold-start deep link reach the app at all is derived from the same manifest the runtime
// registers and decodes against — a second hardcoded list here would silently desynchronise the
// packaged app from the running one.
import { DEEP_LINK_SCHEMES } from "./src/shared/route-manifest"
// The native client takes the place of an installed one, so both builds read one identity.
import { APP_IDS, PRODUCT_NAMES, RELEASE_FILE, type Channel } from "../../scripts/native-package/identity"

const execFileAsync = promisify(execFile)
const packageDir = path.dirname(fileURLToPath(import.meta.url))
const rootDir = path.resolve(packageDir, "../..")
const signScript = path.join(rootDir, "script", "sign-windows.ps1")
// The Electron 42 packaging update briefly installed Linux launchers/icons under
// "opencode-desktop". Keep that hidden desktop entry around so existing GNOME/KDE
// pins still resolve after the canonical app id changes back to ai.opencode.desktop.
const legacyDesktopEntry = path.join(packageDir, "resources", "linux", "opencode-desktop.desktop")
const legacyDesktopEntryFpm = `${legacyDesktopEntry}=/usr/share/applications/opencode-desktop.desktop`

async function signWindows(configuration: { path: string }) {
  if (process.platform !== "win32") return
  if (process.env.GITHUB_ACTIONS !== "true") return

  await execFileAsync(
    "pwsh",
    ["-NoLogo", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", signScript, configuration.path],
    { cwd: rootDir },
  )
}

export type { Channel }

const channel: Channel = (() => {
  const raw = process.env.OPENCODE_CHANNEL
  if (raw === "dev" || raw === "beta" || raw === "prod") return raw
  return "dev"
})()

// Signing + notarization run in CI, OR locally when CODEPUPPY_SIGN=1 (once the Mac "Developer ID
// Application" cert for team RQX6X6A635 exists in the keychain + notary creds are in env). Otherwise a
// local `bun run package:mac` produces an ad-hoc–signed app you can double-click from dist/ — no cert
// needed. See docs/runbooks/distribution.md.
const isCI = process.env.GITHUB_ACTIONS === "true"
const shouldSign = isCI || process.env.CODEPUPPY_SIGN === "1"
// Apple team (Beijing yuanyuji, RQX6X6A635 — same as tideapp) + notary creds are supplied via env at
// sign time (see docs/runbooks/distribution.md / ~/.codepuppy-signing/signing.env), not baked into config.

// #1570 退役守卫:签名开关与身份的环境变量已改为 CODEPUPPY_ 前缀。沿用旧名的 signing.env 不会报错,
// 只会让 shouldSign 为假 ⇒ 本地静默打出未签名的包。所以旧名一出现就拒绝打包,而不是忽略它。
const RETIRED_SIGNING_ENV = ["ALPHA_SIGN", "ALPHA_SIGN_IDENTITY", "ALPHA_MAC_SIGN_IDENTITY"] as const
function rejectRetiredSigningEnv() {
  const found = RETIRED_SIGNING_ENV.filter((name) => process.env[name] !== undefined)
  if (found.length === 0) return
  throw new Error(
    `环境里还有退役的签名变量 ${found.join(", ")} —— 已改名为 CODEPUPPY_ 前缀(${found.map((name) => name.replace(/^ALPHA_/, "CODEPUPPY_")).join(", ")})。` +
      "按 docs/runbooks/distribution.md「签名目录与变量名的一次性改名」改好 signing.env 再打包。",
  )
}

// Own bundle identity (com.tide.*, matching tideapp's convention) — NOT opencode's ai.opencode.desktop.
// userData is NOT keyed on it (main/index.ts APP_IDS is). Changing it resets macOS privacy (TCC) grants and
// Squirrel cannot auto-update across identifiers, so the release that changes it is a manual install
// (#1571, docs/runbooks/distribution.md). scripts/install-local.ts imports this map.
export { APP_IDS }

// #1629:从 0.1.26 起 mac 只出 arm64 包,配置解析时拒绝 Intel 目标。见 docs/runbooks/distribution.md §1。
// 非 mac 平台不读它(win 由 CLI `--x64` 决定),所以这里只在 darwin 上解析,避免影响别的平台打包。
const macTargetArch = process.platform === "darwin" ? resolveMacTargetArch() : undefined
const macTargets = (names: MacOsTargetName[]) =>
  macTargetArch ? names.map((target) => ({ target, arch: [macTargetArch] })) : names

const MAC_TARGET: DesktopTarget = { platform: "darwin", arch: "arm64" }
const WIN_TARGET: DesktopTarget = { platform: "win32", arch: "x64" }
const macMappings = bundledResourceMappings({ manifest: bundledRuntimes, target: MAC_TARGET, packageDir })
const winMappings = bundledResourceMappings({ manifest: bundledRuntimes, target: WIN_TARGET, packageDir })
// Mappings identical for both targets stay top-level; target-specific ones go to mac / win, so a Windows package built on a Mac
// host still copies its own target's trees.
const mappingKey = (mapping: (typeof macMappings.extraResources)[number]) => JSON.stringify(mapping)
const winKeys = new Set(winMappings.extraResources.map(mappingKey))
const macKeys = new Set(macMappings.extraResources.map(mappingKey))
const builderResources = (mappings: typeof macMappings.extraResources) =>
  mappings.map(({ filter, ...mapping }) => (filter ? { ...mapping, filter: [...filter] } : mapping))
const commonResources = builderResources(macMappings.extraResources.filter((mapping) => winKeys.has(mappingKey(mapping))))
const macResources = builderResources(macMappings.extraResources.filter((mapping) => !winKeys.has(mappingKey(mapping))))
const winResources = builderResources(winMappings.extraResources.filter((mapping) => !macKeys.has(mappingKey(mapping))))
const packTarget = (platform: string) => (platform === "darwin" ? MAC_TARGET : platform === "win32" ? WIN_TARGET : undefined)
const packedResources = (
  context: { appOutDir: string; packager: { appInfo: { productFilename: string } } },
  target: DesktopTarget,
) =>
  target.platform === "darwin"
    ? path.join(context.appOutDir, `${context.packager.appInfo.productFilename}.app`, "Contents", "Resources")
    : path.join(context.appOutDir, "resources")

const getBase = (appId: string): Configuration => ({
  artifactName: `${RELEASE_FILE}-\${os}-\${arch}.\${ext}`,
  // MIT requires OpenCode's copyright + permission notice ship with the app (B15 / D10);
  // full text in packages/ext/resources/NOTICE.txt, also surfaced via app.setAboutPanelOptions.
  copyright: "© 2025 opencode (MIT). Code Puppy fork build.",
  directories: {
    output: "dist",
    buildResources: "resources",
  },
  // Linux launchers are .desktop files, so this is the desktop file name,
  // not just the app id. For prod, app id "ai.opencode.desktop" becomes
  // "ai.opencode.desktop.desktop".
  // https://developer.gnome.org/documentation/guidelines/maintainer/integrating.html
  // https://www.electron.build/docs/linux/
  extraMetadata: {
    desktopName: `${appId}.desktop`,
  },
  // #1882 R-04:组装树与生成输入只经声明的 extraResources 目标入包,不进 ASAR 的笼统收录(防源样本 / 生成树 / extraResources 三份混装)。
  files: ["out/**/*", "!out/main/build-context.json", "!out/generated-resources/**", "!out/generated-resources.staging/**", "!out/generated-inputs/**", "resources/**/*"],
  // #1882 R-02:随包资源、嵌套 node_modules 与 asar 解包都从 scripts/bundled-runtimes.manifest.ts 派生(按平台放进 mac / win)。
  // `#1669`:引擎原生资源整棵解包,afterPack 核对包里的落点(scripts/target-arch.ts 的 checkPackagedEngineAssets)。
  asarUnpack: [...macMappings.asarUnpack],
  extraResources: commonResources,
  // C27:Electron fuses 纵深防御。RunAsNode/NODE_OPTIONS/inspect 三个注入原语全关(sidecar 走 utilityProcess
  // 不受影响;引擎围栏派生的 Node 子进程跑核对过的随包 Node,不靠 ELECTRON_RUN_AS_NODE,#1891;preload 的
  // install-cli 只写 ~/.local/bin/codepuppy 启动脚本,不需要 RunAsNode);asar 完整性校验开启(mac 打包时 electron-builder 自动计算 integrity)。
  electronFuses: {
    runAsNode: false,
    enableNodeOptionsEnvironmentVariable: false,
    enableNodeCliInspectArguments: false,
    enableEmbeddedAsarIntegrityValidation: true,
    onlyLoadAppFromAsar: true,
    enableCookieEncryption: true,
    // Child signing changes the video native digests. The regular mac signer
    // seals their updated inventory before the parent app, including ad-hoc builds.
  },
  mac: {
    extraResources: macResources,
    artifactName: `${RELEASE_FILE}-\${os}-\${arch}.\${ext}`,
    category: "public.app-category.developer-tools",
    icon: `resources/icons/icon.icns`,
    // Notarization requires hardenedRuntime + entitlements; only when actually signing.
    hardenedRuntime: shouldSign,
    gatekeeperAssess: false,
    entitlements: "resources/entitlements.plist",
    entitlementsInherit: "resources/entitlements.plist",
    // DESIGN-computer-use §6: what the system shows when computer use first needs Accessibility or Automation.
    extendInfo: {
      NSAccessibilityUsageDescription: "Code Puppy 需要「辅助功能」权限,才能在你让它操作电脑时读取并点按应用窗口里的内容。",
      NSAppleEventsUsageDescription: "Code Puppy 需要控制这个应用,才能在你让它操作浏览器或应用时完成点击和输入。",
    },
    // This helper must retain its strict signature without Electron JIT/injection entitlements.
    signIgnore: [`/codepuppy-fence/${PACKAGE_MANAGER_HELPER}$`],
    identity: shouldSign ? (process.env.CODEPUPPY_SIGN_IDENTITY ?? undefined) : "-",
    sign: async (options) => {
      const { finalizeVideoSignatures } = await import("../ext/scripts/video-runtime-artifacts")
      const { connectorNodeSigningOptions, finalizeLauncherSignatures } = await import("../ext/host/shared/connector-launchers-manifest")
      const { cuaDriverSigningOptions, finalizeCuaSignatures } = await import("../ext/scripts/cua-runtime-artifacts")
      // Resolve through the declared electron-builder dependency; retain its
      // signer, identity, entitlements, retry policy and child-before-parent order.
      const require = createRequire(import.meta.url)
      const builderRequire = createRequire(require.resolve("electron-builder/package.json"))
      const { sign } = builderRequire("app-builder-lib/out/codeSign/macCodeSign")
      await sign({
        ...options,
        optionsForFile: (file: string) => {
          if (path.resolve(file) === path.resolve(options.app)) {
            finalizeLauncherSignatures(path.join(options.app, "Contents/Resources"))
            finalizeVideoSignatures(path.join(options.app, "Contents/Resources"))
            finalizeCuaSignatures(path.join(options.app, "Contents/Resources"), "darwin")
          }
          const node = connectorNodeSigningOptions(file, options.app, path.join(packageDir, "../ext/resources/connector-node-entitlements.plist"))
          if (node) return { ...options.optionsForFile?.(file), ...node }
          // DESIGN-computer-use §6: the bundled cua-driver carries only Apple Events (browser/app automation), not the host's set.
          const cua = cuaDriverSigningOptions(file, options.app, path.join(packageDir, "../ext/resources/cua-driver-entitlements.plist"))
          if (cua) return { ...options.optionsForFile?.(file), ...cua }
          return options.optionsForFile?.(file) ?? {}
        },
      })
    },
    // electron-builder 26.x wants a boolean; notarytool creds/team come from env
    // (APPLE_API_KEY/APPLE_API_KEY_ID/APPLE_API_ISSUER, or APPLE_ID/APPLE_APP_SPECIFIC_PASSWORD/APPLE_TEAM_ID).
    notarize: shouldSign,
    // Signed builds emit dmg+zip (distributable + updater); plain local builds emit the .app directly.
    target: macTargets(shouldSign ? ["dmg", "zip"] : ["dir"]),
  },
  // #1496:装包前核对 —— 正在打的架构 == 目标架构、out/main 里的 node-pty 包名 == 该架构、
  // 该架构的原生包(node-pty / @parcel/watcher)在 node_modules 里且每个 Mach-O 都含这一片;
  // #1564:随包 Office 运行时同样在、且每个 Mach-O 都含这一片。
  // 任一不过即抛,宁可不出包,也不出一个终端打不开的包。
  beforePack: async (context) => {
    if (context.electronPlatformName === "win32") {
      if (Arch[context.arch] !== "x64") throw new Error("Office Windows packages target win32-x64; Unsupported video runtime target")
    }
    if (context.electronPlatformName === "darwin") {
      if (isReleaseBuild(channel, process.env)) assertReleaseSource(packageDir)
      assertMacTargetArch({ packingArch: Arch[context.arch], packageDir })
    }
    const target = packTarget(context.electronPlatformName)
    if (!target) return
    if (Arch[context.arch] !== target.arch) throw new Error("Unsupported video runtime target")
    await verifyBundledRuntimes({ manifest: bundledRuntimes, target, stage: "beforePack", packageDir })
  },
  afterPack: async (context) => {
    const target = packTarget(context.electronPlatformName)
    if (!target) return
    const resourcesDir = packedResources(context, target)
    await verifyBundledRuntimes({ manifest: bundledRuntimes, target, stage: "afterPack", packageDir, resourcesDir })
    if (target.platform === "darwin") {
      const helper = path.join(resourcesDir, "codepuppy-fence", PACKAGE_MANAGER_HELPER)
      if (shouldSign) {
        // Reuse the packager's identity resolution and temporary keychain; no second signing configuration.
        const packager = context.packager
        if (!("codeSigningInfo" in packager) || !("helper" in packager)) throw new Error("Mac signing context missing")
        const keychainFile = (await packager.codeSigningInfo.value).keychainFile
        const config = packager.platformSpecificBuildOptions
        const identity = await packager.helper.findSigningIdentity(false, config.type === "development", config.identity ?? undefined, keychainFile, config)
        if (!identity) throw new Error("package-manager helper signing identity missing")
        signPackageManagerHelper(helper, identity.hash, keychainFile ?? undefined)
      } else signPackageManagerHelper(helper, "-")
    }
  },
  afterSign: async (context) => {
    const target = packTarget(context.electronPlatformName)
    if (!target) return
    const resourcesDir = packedResources(context, target)
    if (target.platform === "win32") {
      // Windows has no parent resource seal: refresh the inventories here; on macOS the sign callback does it before the outer seal.
      const { finalizeVideoSignatures } = await import("../ext/scripts/video-runtime-artifacts")
      const { finalizeLauncherSignatures } = await import("../ext/host/shared/connector-launchers-manifest")
      const { finalizeCuaSignatures } = await import("../ext/scripts/cua-runtime-artifacts")
      finalizeLauncherSignatures(resourcesDir)
      finalizeVideoSignatures(resourcesDir)
      finalizeCuaSignatures(resourcesDir, "win32")
    }
    await verifyBundledRuntimes({ manifest: bundledRuntimes, target, stage: "afterSign", packageDir, resourcesDir })
  },
  dmg: {
    sign: shouldSign,
  },
  protocols: {
    name: "Code Puppy",
    schemes: [...DEEP_LINK_SCHEMES],
  },
  win: {
    extraResources: winResources,
    icon: `resources/icons/icon.ico`,
    signtoolOptions: {
      sign: signWindows,
    },
    target: ["nsis"],
  },
  nsis: {
    oneClick: true,
    perMachine: false,
    installerIcon: `resources/icons/icon.ico`,
    installerHeaderIcon: `resources/icons/icon.ico`,
  },
  linux: {
    icon: `resources/icons`,
    category: "Development",
    executableName: appId,
    desktop: {
      entry: {
        // Match the installed .desktop file and hicolor icon basename so
        // Linux shells can associate the running Electron window with its launcher.
        StartupWMClass: appId,
      },
    },
    target: ["AppImage", "deb", "rpm"],
  },
})

export function getConfig(target: Channel = channel) {
  rejectRetiredSigningEnv()
  const appId = APP_IDS[target]
  const base = getBase(appId)

  switch (target) {
    case "dev": {
      return {
        ...base,
        appId,
        productName: PRODUCT_NAMES[target],
        rpm: { packageName: "codepuppy" },
      }
    }
    case "beta": {
      return {
        ...base,
        appId,
        productName: PRODUCT_NAMES[target],
        protocols: { name: PRODUCT_NAMES[target], schemes: [...DEEP_LINK_SCHEMES] },
        // Own public release repo (impharaon/alpha-code) — NOT anomalyco/opencode, which would auto-
        // download upstream OpenCode over alpha (B9). `beta` channel = pre-release feed.
        publish: { provider: "github", owner: "impharaon", repo: "alpha-code", channel: "beta" },
        rpm: { packageName: "codepuppy-beta" },
      }
    }
    case "prod": {
      return {
        ...base,
        appId,
        productName: PRODUCT_NAMES[target],
        protocols: { name: PRODUCT_NAMES[target], schemes: [...DEEP_LINK_SCHEMES] },
        // Own public release repo (impharaon/alpha-code) — NOT anomalyco/opencode (B9 wrong-owner feed,
        // which would auto-download upstream OpenCode over alpha). `latest` = stable feed.
        publish: { provider: "github", owner: "impharaon", repo: "alpha-code", channel: "latest" },
        deb: { fpm: [legacyDesktopEntryFpm] },
        rpm: { packageName: "codepuppy", fpm: [legacyDesktopEntryFpm] },
      }
    }
  }
}

export default getConfig()
