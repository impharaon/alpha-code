import {
  chmodSync,
  existsSync,
  lstatSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  renameSync,
  rmdirSync,
  rmSync,
} from "node:fs"
import { dirname, join } from "node:path"
import { layoutPaths, USER_DATA_LAYOUT } from "../../../ext/host/main/user-data-layout"
import { writeLayerFile } from "../../../ext/host/main/layer-file"
import type { AppEnvironment } from "../../../ext/host/main/codepuppy-environment"

/** Runs only in the new desktop root, after S14's copy and before any layer consumer/recovery. */
export function cleanupLegacyLayout(input: {
  userDataPath: string
  appDataPath: string
  environment: AppEnvironment
  log: (line: string) => void
}): void {
  const paths = layoutPaths(input.userDataPath)
  if (existsSync(paths.packagesDb) || existsSync(paths.layoutCleanup)) return
  const attempt = (subject: string, run: () => void) => {
    try {
      run()
    } catch {
      input.log(`layout cleanup: ${subject} failed; continuing`)
    }
  }
  const tighten = (file: string) => {
    const stat = lstatSync(file)
    if (stat.isSymbolicLink()) return
    chmodSync(file, stat.isDirectory() ? 0o700 : 0o600)
    if (stat.isDirectory()) readdirSync(file).forEach((name) => tighten(join(file, name)))
  }
  const preserved = ["auth", "byokKeys", "envFile", "dbBackups"] as const
  for (const key of preserved) {
    const source = join(input.userDataPath, USER_DATA_LAYOUT[key])
    const destination = key === "dbBackups" ? paths.backups : paths[key]
    if (!existsSync(source)) continue
    attempt(key, () => {
      if (lstatSync(source).isSymbolicLink()) return
      if (key === "auth") {
        const text = readFileSync(source, "utf8")
        let value: unknown
        try { value = JSON.parse(text) } catch { value = undefined }
        if (
          !value ||
          typeof value !== "object" ||
          Array.isArray(value) ||
          Object.keys(value).sort().join(",") !== "enc,v" ||
          !("v" in value) ||
          value.v !== 1 ||
          !("enc" in value) ||
          typeof value.enc !== "string"
        ) {
          rmSync(source, { force: true })
          return
        }
      }
      mkdirSync(dirname(destination), { recursive: true, mode: 0o700 })
      if (lstatSync(destination, { throwIfNoEntry: false })) {
        if (key !== "dbBackups") return
        const target = lstatSync(destination)
        if (!target.isDirectory() || target.isSymbolicLink() || !lstatSync(source).isDirectory()) return
        for (const name of readdirSync(source)) {
          if (lstatSync(join(destination, name), { throwIfNoEntry: false })) continue
          renameSync(join(source, name), join(destination, name))
          tighten(join(destination, name))
        }
        if (readdirSync(source).length === 0) rmdirSync(source)
        return
      }
      renameSync(source, destination)
      tighten(destination)
    })
  }
  const retained = new Set<string>([USER_DATA_LAYOUT.engineState, USER_DATA_LAYOUT.migrations, ...preserved.map(key => USER_DATA_LAYOUT[key])])
  const legacy = Object.values(USER_DATA_LAYOUT).filter((name) => !retained.has(name))
  // 旧版物理更新记录(UPDATER_STORE)不在这里删:更新器读出后移进当代位置、删旧文件,并由恢复控制器判定、留日志(§4.19,`#1559`)。
  const stores: string[] = []
  attempt("old stores", () =>
    stores.push(
      ...readdirSync(input.userDataPath).filter(
        (name) => name === "default.dat" || name === "opencode.settings" || /^opencode\.[A-Za-z0-9._-]+\.dat$/.test(name),
      ),
    ),
  )
  for (const name of [...legacy, ...stores, "remote-catalog.json", "catalog-channel-state.json"])
    attempt(name, () => rmSync(join(input.userDataPath, name), { recursive: true, force: true }))

  const base = join(input.appDataPath, "codepuppy-state")
  const environment = input.environment
  const realDirectory = (file: string) => {
    try {
      const stat = lstatSync(file)
      return stat.isDirectory() && !stat.isSymbolicLink()
    } catch {
      return false
    }
  }
  const removeEmpty = (file: string) => {
    try {
      rmdirSync(file)
    } catch (error) {
      if (
        error &&
        typeof error === "object" &&
        "code" in error &&
        ["ENOENT", "ENOTEMPTY", "EEXIST"].includes(String(error.code))
      )
        return
      throw error
    }
  }
  if (realDirectory(base)) {
    const envRoot = join(base, "env")
    if (realDirectory(envRoot))
      attempt("environment", () => rmSync(join(envRoot, environment), { recursive: true, force: true }))
    const entries = {
      "mcp-servers": [`${environment}.json`],
      "custom-providers": [`${environment}.json`],
      "project-trust": [`${environment}.json`],
      "fence-workspaces": [`${environment}.json`, `${environment}-write-locations.json`],
      "endpoint-route": [environment],
      "connector-config": [environment],
      "connector-secrets": [environment],
      "egress-grants": [`sites.${environment}.json`, `passes.${environment}.jsonl`],
    }
    for (const [directory, names] of Object.entries(entries)) {
      const parent = join(base, directory)
      if (!realDirectory(parent)) continue
      names.forEach((name) =>
        attempt(`${directory}/${name}`, () => rmSync(join(parent, name), { recursive: true, force: true })),
      )
    }
    if (realDirectory(envRoot)) {
      attempt("empty environment directories", () =>
        readdirSync(envRoot).forEach((name) => {
          if (realDirectory(join(envRoot, name))) removeEmpty(join(envRoot, name))
        }),
      )
      attempt("empty env", () => removeEmpty(envRoot))
    }
    Object.keys(entries).forEach((name) => {
      if (realDirectory(join(base, name))) attempt(`empty ${name}`, () => removeEmpty(join(base, name)))
    })
    attempt("shared cache", () => {
      const names = readdirSync(base)
      if (names.length && !(names.length === 1 && names[0] === "cas")) return
      rmSync(join(base, "cas"), { recursive: true, force: true })
      removeEmpty(base)
    })
  }
  const remaining = preserved.filter(key => existsSync(join(input.userDataPath, USER_DATA_LAYOUT[key])))
  if (remaining.length) {
    input.log(`layout cleanup: retained ${remaining.join(", ")}; cleanup will retry`)
    return
  }
  attempt("marker", () => writeLayerFile(paths.layoutCleanup, JSON.stringify({ v: 1 })))
}
