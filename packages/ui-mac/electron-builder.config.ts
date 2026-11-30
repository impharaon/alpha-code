import { execFile } from "node:child_process"
import path from "node:path"
import { createRequire } from "node:module"
import { fileURLToPath } from "node:url"
import { promisify } from "node:util"

import { Arch, type Configuration, type MacOsTargetName } from "electron-builder"

import {
  ENGINE_ASSETS_DIR,
  OFFICE_RUNTIME_BUILD_DIR,
  RIPGREP_BUILD_DIR,
  VIDEO_RUNTIME_BUILD_DIR,
  assertMacTargetArch,
  checkOfficeRuntime,
  assertPackagedEngineAssets,
  resolveMacTargetArch,
} from "./scripts/target-arch"
import { DOCUMENT_ASSET_BUILD_DIR, readDocumentAssets } from "./src/main/document-resources"
import { assertReleaseSource } from "./scripts/release-source"
import { isReleaseBuild } from "./scripts/build-identity"
// The launcher authority is loaded inside the hooks that use it (as the video runtime is): the config stays light at load.
import { CONNECTOR_LAUNCHER_BUILD_DIR } from "./src/main/connector-launcher-paths"
import { signPackageManagerHelper } from "./scripts/build-package-manager-helper"
import { PACKAGE_MANAGER_HELPER } from "./src/main/package-manager-helper"

// REQ-089 AC3: the OS protocol list has exactly one source. The installer metadata that makes a
// cold-start deep link reach the app at all is derived from the same manifest the runtime
// registers and decodes against — a second hardcoded list here would silently desynchronise the
// packaged app from the running one.
import { DEEP_LINK_SCHEMES } from "./src/shared/route-manifest"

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

export type Channel = "dev" | "beta" | "prod"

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
export const APP_IDS = {
  dev: "com.tide.codepuppy.dev",
  beta: "com.tide.codepuppy.beta",
  prod: "com.tide.codepuppy",
} as const

// #1629:从 0.1.26 起 mac 只出 arm64 包,配置解析时拒绝 Intel 目标。见 docs/runbooks/distribution.md §1。
// 非 mac 平台不读它(win 由 CLI `--x64` 决定),所以这里只在 darwin 上解析,避免影响别的平台打包。
const macTargetArch = process.platform === "darwin" ? resolveMacTargetArch() : undefined
const macTargets = (names: MacOsTargetName[]) =>
  macTargetArch ? names.map((target) => ({ target, arch: [macTargetArch] })) : names

const getBase = (appId: string): Configuration => ({
  artifactName: "codepuppy-${os}-${arch}.${ext}",
  // MIT requires OpenCode's copyright + permission notice ship with the app (B15 / D10);
  // full text in resources/NOTICE.txt, also surfaced via app.setAboutPanelOptions.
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
  files: ["out/**/*", "resources/**/*"],
  // `#1669`:引擎的原生资源(node-pty 的 pty.node 与 spawn-helper、parcel watcher、FFI 的 .node …)由 electron.vite.config.ts
  // 拷到这里,引擎按自己 chunk 的位置找它们。node-pty 把 spawn-helper 路径里的 app.asar 换成 app.asar.unpacked 后直接执行;
  // .node 经 Electron 的 asar 层装载,解包的文件用真路径,打进 asar 的只能被解到临时目录 —— 签名步骤签不到、库校验认不得。
  // 0.1.26 的 v1 引擎从 node_modules 装这些包,electron-builder 自动解包原生包;这棵树它不认得,所以显式解包整棵。
  // afterPack 核对包里的落点(下方,scripts/target-arch.ts 的 checkPackagedEngineAssets)。
  asarUnpack: [`${ENGINE_ASSETS_DIR}/**`],
  extraResources: [
    { from: CONNECTOR_LAUNCHER_BUILD_DIR + "/${os}-${arch}/", to: "connector-launchers/" },
    ...(process.platform === "darwin" || process.platform === "win32" ? [
      { from: `${DOCUMENT_ASSET_BUILD_DIR}/`, to: "document-assets/" },
      { from: `${DOCUMENT_ASSET_BUILD_DIR}/node_modules/`, to: "document-assets/node_modules/" },
    ] : []),
    // (REQ-076 T1 清理)原有指向 native/ 的条目为上游 desktop 遗留死配置:alpha 无 native/ 目录
    // (mac_window.node/swift-build 未克隆),打包时恒为空 no-op,已删。
    {
      // Bundled builtin skills (Extension Hub E1b): land at process.resourcesPath/skills so the main
      // process (ext-fs-installer.installBuiltinSkill) can copy them into the user's scanned dir.
      from: "resources/skills/",
      to: "skills/",
    },
    {
      // REQ-036 出厂技能(alpha 自写,如 agent-creator):经 skills.paths 注入引擎、零安装即用。
      // skill-creator 不在此目录 —— 它原位在 skills/(catalog 资产)被 factory-skills.ts 直接引用。
      from: "resources/factory-skills/",
      to: "factory-skills/",
    },
    {
      // REQ-133:四格式 Code Puppy stdio MCP 共用的一份 Python server。catalog 命令中的
      // {codepuppyResources} 由 main 替换为 process.resourcesPath,不让 renderer 猜 app 路径。
      from: "dist-video/",
      to: "video-mcp/",
    },
    {
      from: VIDEO_RUNTIME_BUILD_DIR + "/${os}-${arch}/",
      to: "video-mcp/",
    },
    {
      from: "resources/pinned-files.json",
      to: "pinned-files.json",
    },
    {
      from: "resources/office-mcp/",
      to: "office-mcp/",
    },
    { from: "resources/document-runtime/", to: "document-runtime/" },
    {
      // REQ-023 T2:官方 agent md 资产(#361 起由 collectBuiltinAgentPayload 收集 → CAS →
      // 事务安装落 ~/.alpha/agents)。
      from: "resources/agents/",
      to: "agents/",
    },
    {
      // MIT license/attribution shipped inside the app (B15). Also surfaced natively via
      // app.setAboutPanelOptions in src/main/index.ts.
      from: "resources/NOTICE.txt",
      to: "NOTICE.txt",
    },
    {
      // REQ-102(#194):packaged extension seed(只读浏览面)。快照由
      // scripts/sync-extension-seed.mjs 从 alpha-web 已验签 stable 链交叉复核生成
      // (alpha-web contracts/extension-seed/CONTRACT.md §6.1),禁手编;落点
      // <process.resourcesPath>/extension-seed(seed.lock.json + NOTICE.md + blobs CAS 布局),
      // main 经 ext-seed.readPackagedSeed 消费(不安装、不启用)。
      from: "resources/extension-seed/",
      to: "extension-seed/",
    },
    {
      // B6(=G1):@codepuppy/ext 自包含 ESM bundle(prebuild 已构建)。落点
      // <resources>/codepuppy-ext/plugin.js,main 经 codepuppy-ext-plugin.ts 解析后由 sidecar 注入
      // OPENCODE_CONFIG_CONTENT 的 `plugin` 数组(零改上游,ADR-002/006)。
      // `#1419`(REQ-228):bundle 旁边多一份 photon 的 wasm(`*.wasm`,Bun.build 按 `with { type: "file" }`
      // 复制到 dist/ 并带哈希名)—— plugin.js 用 `import.meta.url` 相对解析它,所以两者必须落在同一目录。
      // 漏了它不会红在打包,会红在第一次识图(装 photon 时 ENOENT ⇒ 图片一律按「本机无法解码」处理)。
      // `#1578`(REQ-236 §2.6-7):bundled-tools.json = ext 构建写出的随包清单(plugin.js 的 sha256 + 自有工具名),
      // main 经启动文档的 paths.extBundledManifest 指给引擎(`#1698`);漏了它不会红在打包,而是自有工具全部按第三方插件显示。
      from: "../ext/dist/",
      to: "codepuppy-ext/",
      // `#1667`:2.x 只装目录形式的本地插件,目录入口是 `server.js`(L3 的构建产出);<resources>/codepuppy-ext 整个目录交给引擎。
      filter: ["server.js", "plugin.js", "*.wasm", "bundled-tools.json"],
    },
    {
      // S17 T3(C17):构建期生成的 DB 迁移支持面清单(scripts/gen-db-expected.ts,prebuild 保证新鲜)。
      // db-safety 预检据此判定「DB 超前(阻断)/ 将前进(pre-migration 备份)」;文件 gitignore(构建产物)。
      from: "resources/db-expected-migrations.json",
      to: "db-expected-migrations.json",
    },
    // REQ-159(`#1321`):引擎进程围栏的原生模块(prebuild 里 scripts/build-fence-addon.ts 编出的 **fat**
    // .node,arm64 + x86_64 同一个文件;缺任一片构建本身就红)。落点 <resources>/codepuppy-fence/codepuppy_fence.node,
    // 与 U1(`#1316`)实测加载得了的 extraResources 路径同形;electron-builder 深签时把它签成与 pty.node 同 Team。
    // sidecar 起不来而不是静默无围栏:文件缺席 ⇒ main 拒 fork(process-fence-plan.ts)。只在 darwin 声明 ——
    // 别的平台没有 seatbelt,不带这条(否则 `from` 不存在会炸 win/linux 打包)。
    ...(process.platform === "darwin"
      ? [
          {
            from: "native/codepuppy-fence/build/",
            to: "codepuppy-fence/",
            filter: ["codepuppy_fence.node", PACKAGE_MANAGER_HELPER],
          },
          // DESIGN-domestic-cloud-connectivity §4.8:搜索工具随包的 ripgrep(prebuild 里 scripts/build-ripgrep.ts 按引擎 binary.ts
          // 钉住的版本与 sha256 取目标架构那一份)。落点 <resources>/ripgrep/rg,server.ts 把这个目录追加到引擎 PATH 末尾;
          // 深签时与其它内嵌二进制同 Team 签名;afterPack 的 checkBundledRipgrep 核对它在、可执行、含目标片。
          {
            from: `${RIPGREP_BUILD_DIR}/${macTargetArch}/`,
            to: "ripgrep/",
          },
        ]
      : []),
  ],
  // C27:Electron fuses 纵深防御。RunAsNode/NODE_OPTIONS/inspect 三个注入原语全关(全仓无
  // ELECTRON_RUN_AS_NODE 用法,sidecar 走 utilityProcess 不受影响;preload 的 install-cli 为无
  // handler 死通道);asar 完整性校验开启(mac 打包时 electron-builder 自动计算 integrity)。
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
    extraResources: [{ from: `${OFFICE_RUNTIME_BUILD_DIR}/${macTargetArch ?? "arm64"}/`, to: "office-runtime/" }],
    artifactName: "codepuppy-${os}-${arch}.${ext}",
    category: "public.app-category.developer-tools",
    icon: `resources/icons/icon.icns`,
    // Notarization requires hardenedRuntime + entitlements; only when actually signing.
    hardenedRuntime: shouldSign,
    gatekeeperAssess: false,
    entitlements: "resources/entitlements.plist",
    entitlementsInherit: "resources/entitlements.plist",
    // This helper must retain its strict signature without Electron JIT/injection entitlements.
    signIgnore: [`/codepuppy-fence/${PACKAGE_MANAGER_HELPER}$`],
    identity: shouldSign ? (process.env.CODEPUPPY_SIGN_IDENTITY ?? undefined) : "-",
    sign: async (options) => {
      const { finalizeVideoSignatures } = await import("./scripts/video-runtime-artifacts")
      const { connectorNodeSigningOptions, finalizeLauncherSignatures } = await import("./src/main/connector-launchers")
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
          }
          const node = connectorNodeSigningOptions(file, options.app, path.join(packageDir, "resources/connector-node-entitlements.plist"))
          if (node) return { ...options.optionsForFile?.(file), ...node }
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
      const problems = checkOfficeRuntime(path.join(packageDir, OFFICE_RUNTIME_BUILD_DIR, "win32-x64"), "x64", "win32")
      if (problems.length) throw new Error(problems.join("\n"))
    }
    if (context.electronPlatformName === "darwin") {
      if (isReleaseBuild(channel, process.env)) assertReleaseSource(packageDir)
      assertMacTargetArch({ packingArch: Arch[context.arch], packageDir })
    }
    if (context.electronPlatformName !== "darwin" && context.electronPlatformName !== "win32") return
    readDocumentAssets(path.join(packageDir, DOCUMENT_ASSET_BUILD_DIR))
    const target = context.electronPlatformName === "darwin" ? "darwin-arm64" : "win32-x64"
    const { checkLauncherBundle } = await import("./src/main/connector-launchers")
    await checkLauncherBundle(path.join(packageDir, CONNECTOR_LAUNCHER_BUILD_DIR, target === "darwin-arm64" ? "mac-arm64" : "win-x64"), target)
    if (Arch[context.arch] !== (target === "darwin-arm64" ? "arm64" : "x64"))
      throw new Error("Unsupported video runtime target")
    const { checkVideoRuntime } = await import("./scripts/video-runtime-artifacts")
    await checkVideoRuntime(
      path.join(packageDir, VIDEO_RUNTIME_BUILD_DIR, target === "darwin-arm64" ? "mac-arm64" : "win-x64"),
      target,
    )
  },
  afterPack: async (context) => {
    if (context.electronPlatformName !== "darwin" && context.electronPlatformName !== "win32") return
    const mac = context.electronPlatformName === "darwin"
    const resourcesDir = mac
      ? path.join(context.appOutDir, `${context.packager.appInfo.productFilename}.app`, "Contents", "Resources")
      : path.join(context.appOutDir, "resources")
    readDocumentAssets(path.join(resourcesDir, "document-assets"))
    const { checkLauncherBundle } = await import("./src/main/connector-launchers")
    await checkLauncherBundle(path.join(resourcesDir, "connector-launchers"), mac ? "darwin-arm64" : "win32-x64")
    if (mac) assertPackagedEngineAssets({ resourcesDir, packingArch: Arch[context.arch] })
    const { checkVideoRuntime } = await import("./scripts/video-runtime-artifacts")
    await checkVideoRuntime(path.join(resourcesDir, "video-mcp"), mac ? "darwin-arm64" : "win32-x64")
    if (mac) {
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
    const mac = context.electronPlatformName === "darwin"
    if (!mac && context.electronPlatformName !== "win32") return
    const resources = mac
      ? path.join(context.appOutDir, `${context.packager.appInfo.productFilename}.app`, "Contents/Resources")
      : path.join(context.appOutDir, "resources")
    const { finalizeVideoSignatures, checkVideoRuntime } = await import("./scripts/video-runtime-artifacts")
    const { checkLauncherBundle, finalizeLauncherSignatures } = await import("./src/main/connector-launchers")
    if (!mac) {
      finalizeLauncherSignatures(resources)
      finalizeVideoSignatures(resources)
    }
    await checkLauncherBundle(path.join(resources, "connector-launchers"), mac ? "darwin-arm64" : "win32-x64")
    await checkVideoRuntime(path.join(resources, "video-mcp"), mac ? "darwin-arm64" : "win32-x64")
  },
  dmg: {
    sign: shouldSign,
  },
  protocols: {
    name: "Code Puppy",
    schemes: [...DEEP_LINK_SCHEMES],
  },
  win: {
    extraResources: [{ from: `${OFFICE_RUNTIME_BUILD_DIR}/win32-x64/`, to: "office-runtime/" }],
    icon: `resources/icons/icon.ico`,
    signtoolOptions: {
      sign: signWindows,
    },
    target: ["nsis"],
    verifyUpdateCodeSignature: false,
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
        productName: "Code Puppy",
        rpm: { packageName: "codepuppy" },
      }
    }
    case "beta": {
      return {
        ...base,
        appId,
        productName: "Code Puppy Beta",
        protocols: { name: "Code Puppy Beta", schemes: [...DEEP_LINK_SCHEMES] },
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
        productName: "Code Puppy",
        protocols: { name: "Code Puppy", schemes: [...DEEP_LINK_SCHEMES] },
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
