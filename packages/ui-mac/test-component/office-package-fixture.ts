// #1895 单元三:办公技能树只在预装的 `package:office` 种子里(随包 factory-skills 已退役)。要用它的文件
// (template.cjs、apply_theme.cjs、各格式技能)的测试从同一份种子取 —— 与用户安装拿到的是同一批经清单校验的字节,
// 不手抄一份替身。主进程包账本只在 installOfficePackage 里按需加载,ext 的测试只解包、不碰账本。
import { mkdirSync, writeFileSync } from "node:fs"
import { dirname, join } from "node:path"
import { readPreinstallSeed, seedPackageFiles, type PreinstallSeedPackage } from "../src/main/first-party-seed"

export const UI_MAC_RESOURCES = join(import.meta.dir, "../../ext/resources")
// 与 src/main/document-office-skills.ts 的 OFFICE_PACKAGE_ID / OFFICE_DOCS_SKILL 同值;那边的生产解析读的就是这两个,
// installOfficePackage 之后经它解析不到会让 document-generation.test.ts 当场红。
const OFFICE_PACKAGE = "package:office"
const OFFICE_DOCS = "office-docs"

function officeSeed(resourcesRoot: string) {
  const seed = readPreinstallSeed(resourcesRoot)
  const item = seed.packages.find((entry) => entry.id === OFFICE_PACKAGE)
  if (!item) throw Error(`${OFFICE_PACKAGE} is not in the preinstall seed`)
  const skill = item.manifest.entries.find((entry) => entry.kind === "skill" && entry.sourceName === OFFICE_DOCS)
  if (!skill || skill.kind !== "skill") throw Error(`${OFFICE_PACKAGE} has no ${OFFICE_DOCS} skill`)
  return { seed, item, directory: skill.directory }
}

/** Unpack the seed's `package:office` tree under `destination`; returns its root and the office-docs skill directory. */
export async function unpackOfficePackage(destination: string, resourcesRoot = UI_MAC_RESOURCES) {
  const { item, directory } = officeSeed(resourcesRoot)
  for (const [path, bytes] of await seedPackageFiles(resourcesRoot, item)) {
    mkdirSync(dirname(join(destination, path)), { recursive: true })
    writeFileSync(join(destination, path), bytes)
  }
  return { root: destination, skills: join(destination, directory) }
}

/** Install `package:office` into a real packages store at `userData` through the production preinstall reconcile. */
export async function installOfficePackage(userData: string, resourcesRoot = UI_MAC_RESOURCES) {
  const { packageStoreFixture } = await import("./package-store-fixture")
  const { reconcilePreinstalledPackages } = await import("../src/main/first-party-reconcile")
  const { packagesStore } = await import("../src/main/packages-store/service")
  const ledger = packageStoreFixture(userData)
  const { seed, item } = officeSeed(resourcesRoot)
  const report = await reconcilePreinstalledPackages({
    store: packagesStore(),
    userDataPath: userData,
    seed: { ...seed, packages: [item] },
    readSeedFiles: (entry: PreinstallSeedPackage) => seedPackageFiles(resourcesRoot, entry),
    warn: (warning) => {
      throw Error(`office seed reconcile warned: ${JSON.stringify(warning)}`)
    },
  })
  if (!report.installed.includes(OFFICE_PACKAGE)) throw Error(`office seed not installed: ${JSON.stringify(report)}`)
  return ledger
}
