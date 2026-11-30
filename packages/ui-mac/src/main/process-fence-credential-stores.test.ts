// DESIGN-stored-credentials-fence §4.5 / §4.1 isStoreTarget(P-22):凭据存放点的真实目标清单,以及由它按 device + inode 判「这个路径是否指向
// 某个存放点」。真盘、生产 realpathSync.native / statSync;临时目录里的假存放点,不碰任何真实凭据。
import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import * as fs from "node:fs"
import * as os from "node:os"
import * as path from "node:path"
import { credentialStores, readCredentialTable, readRegularFileNoFollow } from "./codepuppy-secret-files"
import { credentialReferenceGuard, planCredentialStores } from "./process-fence-plan"

const realpath = (p: string) => fs.realpathSync.native(p)
const stat = (p: string) => fs.statSync(p, { bigint: true })
let base = ""
let userData = ""

beforeEach(() => {
  base = realpath(fs.mkdtempSync(path.join(os.tmpdir(), "cp-credential-stores-")))
  userData = path.join(base, "userData")
  fs.mkdirSync(path.join(userData,"state"),{recursive:true})
  fs.mkdirSync(path.join(userData, "codepuppy-mcp-secrets", "alpha", "v-0000aaaa"), { recursive: true })
  fs.writeFileSync(path.join(userData, "codepuppy-mcp-secrets", "alpha", "v-0000aaaa", "TOKEN"), "FAKE-alpha")
  fs.writeFileSync(path.join(userData, "codepuppy.env"), "FAKE_ENV=1")
})
afterEach(() => {
  fs.rmSync(base, { recursive: true, force: true })
})

describe("planCredentialStores", () => {
  test("real parent + name for every store; a store that is a symlink adds its real target; a userData reached through a symlink is written as its real path", () => {
    const elsewhere = path.join(base, "elsewhere-secrets")
    fs.mkdirSync(elsewhere)
    fs.symlinkSync(elsewhere, path.join(userData, "codepuppy-secrets"))
    const linkedUserData = path.join(base, "linked-userData")
    fs.symlinkSync(userData, linkedUserData)
    const rules = planCredentialStores(credentialStores({ userDataPath: linkedUserData }), { realpath })
    expect(rules).toEqual([
      { kind: "subpath", path: path.join(userData, "codepuppy-secrets") },
      { kind: "subpath", path: elsewhere },
      { kind: "subpath", path: path.join(userData, "codepuppy-mcp-secrets") },
      { kind: "literal", path: path.join(userData, "codepuppy.env") },
      { kind: "literal", path: path.join(userData, "codepuppy-auth.json") },
      { kind: "literal", path: path.join(userData, "codepuppy-pkce.json") },
      { kind: "literal", path: path.join(userData, "codepuppy-byok-keys.json") },
      { kind: "subpath", path: path.join(userData, "Crashpad") },
      { kind: "subpath", path: path.join(userData, "state/migrations") },
    ])
  })

  test("a parent that cannot be resolved throws (the caller refuses)", () => {
    expect(() => planCredentialStores(credentialStores({ userDataPath: path.join(base, "missing") }), { realpath })).toThrow()
  })
})

describe("credentialReferenceGuard.isStoreTarget", () => {
  // firmlink 写法与大小写不敏感的 APFS 是 macOS 的事实
  test.skipIf(process.platform !== "darwin")("by identity: the canonical path, a workspace symlink, a relative path, a case variant, the firmlink spelling, a hard link to a file-type store (codepuppy.env) and a hard link to a file inside a directory-type store all point into a store; an unrelated file does not; an unresolvable path counts as a store", () => {
    const token = path.join(userData, "codepuppy-mcp-secrets", "alpha", "v-0000aaaa", "TOKEN")
    const workspace = path.join(base, "workspace")
    fs.mkdirSync(workspace)
    fs.symlinkSync(token, path.join(workspace, "link"))
    fs.symlinkSync(path.join(userData, "codepuppy-mcp-secrets"), path.join(workspace, "dir-link"))
    fs.linkSync(path.join(userData, "codepuppy.env"), path.join(workspace, "hard"))
    fs.linkSync(token, path.join(workspace, "hard-inner"))
    fs.writeFileSync(path.join(workspace, "notes.txt"), "plain")
    const caseVariant = token.replace("codepuppy-mcp-secrets", "CODEPUPPY-MCP-SECRETS")
    const firmlink = path.join("/System/Volumes/Data", token)
    // the spellings really open the store file on this machine (APFS is case-insensitive; /System/Volumes/Data is the data volume)
    for (const alias of [caseVariant, firmlink]) expect(fs.readFileSync(alias, "utf8")).toBe("FAKE-alpha")
    const stores = credentialStores({ userDataPath: userData })
    const identities = new Set<string>()
    readCredentialTable(stores, undefined, identities)
    const { isStoreTarget } = credentialReferenceGuard(planCredentialStores(stores, { realpath }), identities, { realpath, stat, readRegular: readRegularFileNoFollow })
    for (const p of [
      token,
      path.join(workspace, "link"),
      path.join(workspace, "dir-link", "alpha", "v-0000aaaa", "TOKEN"),
      path.relative(process.cwd(), token),
      caseVariant,
      firmlink,
      path.join(workspace, "hard"),
      path.join(workspace, "hard-inner"),
      path.join(userData, "codepuppy-mcp-secrets", "alpha", "v-0000aaaa", "NOT-YET"),
    ])
      expect(isStoreTarget(p), p).toBe(true)
    expect(isStoreTarget(path.join(workspace, "notes.txt"))).toBe(false)
    expect(isStoreTarget(userData)).toBe(false)
  })
})

// Integration: current and historical stores retained in L are deny-only credential locations.
test("current and historical legacy sensitive stores are protected without importing their credentials", () => {
  const legacy = path.join(base, "legacy")
  fs.mkdirSync(legacy)
  const stores = credentialStores({ userDataPath: userData, legacyUserDataPath: legacy })
  const rules = planCredentialStores(stores, { realpath })
  const files = [
    ...["codepuppy-secrets", "codepuppy-mcp-secrets", "alpha-secrets", "alpha-mcp-secrets"].map(name => {
      fs.mkdirSync(path.join(legacy, name))
      return { name, kind: "subpath" as const, file: path.join(legacy, name, "TOKEN") }
    }),
    ...["codepuppy.env", "codepuppy-auth.json", "codepuppy-pkce.json", "codepuppy-byok-keys.json", "alpha.env", "alpha-auth.json", "alpha-pkce.json", "alpha-byok-keys.json"].map(name => ({ name, kind: "literal" as const, file: path.join(legacy, name) })),
  ]
  for (const { name, kind, file } of files) {
    fs.writeFileSync(file, "FAKE-legacy-not-imported")
    const entry = stores.find(store => store.path === path.join(legacy, name))
    expect(entry?.table, name).toBe(false)
    expect(rules).toContainEqual({ kind, path: path.join(legacy, name) })
  }
  const table = readCredentialTable(stores)
  const guard = credentialReferenceGuard(rules, new Set(), { realpath, stat, readRegular: readRegularFileNoFollow })
  for (const { file } of files) {
    expect(guard.isStoreTarget(file), file).toBe(true)
    expect(table).not.toHaveProperty(file)
  }
  expect(Object.keys(table).some(file => file.startsWith(legacy + path.sep))).toBe(false)
  expect(rules).toContainEqual({ kind: "subpath", path: path.join(userData, "state/migrations") })
})
