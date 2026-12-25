// Unit tests for the A6 {file:} secret channel (codepuppy-secret-files.ts). This is security-path code:
// syncSecretFiles decides which secrets exist on disk for the sidecar's config refs, and — just as
// load-bearing — which get REVOKED (logout / key removal must delete the file, or a dead provider
// keeps resurrecting with a stale key).

import { afterEach, beforeEach, describe, expect, spyOn, test } from "bun:test"
import * as fs from "node:fs"
import * as os from "node:os"
import * as path from "node:path"
import {
  applyPlatformCredentialsHot,
  credentialLayout,
  customProviderSecretName,
  hasSecretFile,
  readCredentialTable,
  secretEnvVars,
  secretFilePath,
  secretFileRef,
  syncSecretFiles,
} from "../../../ext/host/main/codepuppy-secret-files"

let tmp = ""

test("secret synchronization uses one atomic replacement per value", () => {
  const rename = spyOn(fs, "renameSync")
  try {
    syncSecretFiles(tmp, { CODEPUPPY_API_KEY: "fixture-token" })
    expect(rename.mock.calls).toHaveLength(1)
  } finally { rename.mockRestore() }
})

beforeEach(() => {
  tmp = fs.mkdtempSync(path.join(os.tmpdir(), "codepuppy-secret-files-"))
})
afterEach(() => {
  fs.rmSync(tmp, { recursive: true, force: true })
})

describe("secretEnvVars", () => {
  test("covers the platform bearer, the cloud dispatch token and every catalog BYOK keyEnv; no cloud MCP token (#1897)", () => {
    const vars = secretEnvVars()
    expect(vars).toContain("CODEPUPPY_API_KEY")
    expect(vars).toContain("CODEPUPPY_CLOUD_TOKEN")
    // #1897(ADR-055):桌面不再连云 MCP,它的令牌不再物化;旧版本留下的那份按「不在名单 = 退役」被同一轮删掉(下一条用例同法)
    expect(vars).not.toContain("CODEPUPPY_MCP_TOKEN")
    expect(vars).toContain("DEEPSEEK_API_KEY") // catalog byok provider
  })
})

describe("syncSecretFiles", () => {
  test("writes one 0600 file per present var inside a 0700 dir", () => {
    const result = syncSecretFiles(tmp, { CODEPUPPY_API_KEY: "jwt-abc", DEEPSEEK_API_KEY: "sk-123" })
    expect(result.written.sort()).toEqual(["CODEPUPPY_API_KEY", "DEEPSEEK_API_KEY"])

    const file = secretFilePath(tmp, "CODEPUPPY_API_KEY")
    expect(fs.readFileSync(file, "utf8")).toBe("jwt-abc")
    expect(fs.statSync(file).mode & 0o777).toBe(0o600)
    expect(fs.statSync(path.dirname(file)).mode & 0o777).toBe(0o700)
    expect(hasSecretFile(tmp, "CODEPUPPY_API_KEY")).toBe(true)
  })

  test("absent or empty vars produce no file", () => {
    syncSecretFiles(tmp, { DEEPSEEK_API_KEY: "" })
    expect(hasSecretFile(tmp, "DEEPSEEK_API_KEY")).toBe(false)
    expect(hasSecretFile(tmp, "CODEPUPPY_API_KEY")).toBe(false)
  })

  test("REVOKES the file when the var disappears (logout / key removed)", () => {
    syncSecretFiles(tmp, { CODEPUPPY_API_KEY: "jwt-abc" })
    expect(hasSecretFile(tmp, "CODEPUPPY_API_KEY")).toBe(true)

    const result = syncSecretFiles(tmp, {})
    expect(result.removed).toContain("CODEPUPPY_API_KEY")
    expect(hasSecretFile(tmp, "CODEPUPPY_API_KEY")).toBe(false)
  })

  test("sweeps leftover files that no longer map to any known secret var", () => {
    syncSecretFiles(tmp, {}) // creates the dir
    const stale = secretFilePath(tmp, "RETIRED_PROVIDER_KEY")
    fs.writeFileSync(stale, "old")

    const result = syncSecretFiles(tmp, {})
    expect(result.removed).toContain("RETIRED_PROVIDER_KEY")
    expect(fs.existsSync(stale)).toBe(false)
  })

  test("re-running refreshes values in place (key rotation)", () => {
    syncSecretFiles(tmp, { CODEPUPPY_API_KEY: "old" })
    syncSecretFiles(tmp, { CODEPUPPY_API_KEY: "new" })
    expect(fs.readFileSync(secretFilePath(tmp, "CODEPUPPY_API_KEY"), "utf8")).toBe("new")
    expect(fs.statSync(secretFilePath(tmp, "CODEPUPPY_API_KEY")).mode & 0o777).toBe(0o600)
  })
})

// REQ-226 `#1343`: off-catalog custom provider keys enter this channel through `extra` (keychain store →
// file, no env hop). Same revocation semantics as env vars: absent on the next sync ⇒ swept.
describe("syncSecretFiles — extra (custom provider keys, keychain → file)", () => {
  const a = customProviderSecretName("my-endpoint")
  const b = customProviderSecretName("other-endpoint")

  test("customProviderSecretName: lowercase-prefixed, never a catalog var name", () => {
    expect(a).toBe("custom-provider--my-endpoint")
    expect(secretEnvVars()).not.toContain(a)
  })

  test("two extra names are each written 0600, reported in `written`, and survive the leftover sweep", () => {
    const result = syncSecretFiles(tmp, {}, { [a]: "value-a", [b]: "value-b" })
    expect(result.written.sort()).toEqual([a, b].sort())
    expect(result.removed).toEqual([])
    expect(fs.readFileSync(secretFilePath(tmp, a), "utf8")).toBe("value-a")
    expect(fs.readFileSync(secretFilePath(tmp, b), "utf8")).toBe("value-b")
    expect(fs.statSync(secretFilePath(tmp, a)).mode & 0o777).toBe(0o600)
    // A second sync with the same extra keeps both — they are in the wanted set, not "leftovers".
    const again = syncSecretFiles(tmp, {}, { [a]: "value-a", [b]: "value-b" })
    expect(again.removed).toEqual([])
    expect(hasSecretFile(tmp, a)).toBe(true)
    expect(hasSecretFile(tmp, b)).toBe(true)
  })

  test("a name absent from `extra` on the next sync is REVOKED (key / provider removed); the other stays", () => {
    syncSecretFiles(tmp, {}, { [a]: "value-a", [b]: "value-b" })
    const result = syncSecretFiles(tmp, {}, { [b]: "value-b" })
    expect(result.removed).toContain(a)
    expect(hasSecretFile(tmp, a)).toBe(false)
    expect(hasSecretFile(tmp, b)).toBe(true)
  })

  test("an empty extra value produces no file and removes a stale one", () => {
    syncSecretFiles(tmp, {}, { [a]: "value-a" })
    const result = syncSecretFiles(tmp, {}, { [a]: "" })
    expect(hasSecretFile(tmp, a)).toBe(false)
    expect(result.removed).toContain(a)
  })

  test("extra and env-derived files coexist; neither sweeps the other", () => {
    const result = syncSecretFiles(tmp, { CODEPUPPY_API_KEY: "jwt-abc" }, { [a]: "value-a" })
    expect(result.written.sort()).toEqual(["CODEPUPPY_API_KEY", a].sort())
    expect(hasSecretFile(tmp, "CODEPUPPY_API_KEY")).toBe(true)
    expect(hasSecretFile(tmp, a)).toBe(true)
  })

  test("fail closed: an extra name that is not a plain file name throws (spawnLocalServer then refuses to fork)", () => {
    expect(() => syncSecretFiles(tmp, {}, { "../escape": "v" })).toThrow(/plain file name/)
    expect(() => syncSecretFiles(tmp, {}, { "": "v" })).toThrow(/plain file name/)
    expect(fs.existsSync(path.join(tmp, "escape"))).toBe(false)
  })
})

describe("secretFileRef", () => {
  test("emits the {file:<abs path>} token opencode's ConfigVariable.substitute resolves", () => {
    expect(secretFileRef(tmp, "CODEPUPPY_API_KEY")).toBe(`{file:${path.join(tmp, "credentials/secrets", "CODEPUPPY_API_KEY")}}`)
  })

  test("paths with spaces stay inside the token (upstream matcher stops only at '}')", () => {
    const spaced = fs.mkdtempSync(path.join(os.tmpdir(), "Application Support-"))
    try {
      const ref = secretFileRef(spaced, "CODEPUPPY_API_KEY")
      expect(ref.startsWith("{file:")).toBe(true)
      expect(ref.endsWith("}")).toBe(true)
      expect(ref).toContain("Application Support-")
    } finally {
      fs.rmSync(spaced, { recursive: true, force: true })
    }
  })
})

// DESIGN-stored-credentials-fence §4.3:存放点清单与进程内凭据表(值都是一眼可辨的假值)。
describe("credentialLayout / readCredentialTable", () => {
  test("fence and table sources stay separate", () => {
    const layout = credentialLayout({ userDataPath: "/u", officialRuntimeParent: "/runtime" })
    expect(layout.fence).toEqual([
      { path: "/u/credentials", kind: "dir" }, { path: "/u/Crashpad", kind: "dir" },
      { path: "/u/state/migrations", kind: "dir" },
      // D24: the current desktop root carries every current and historical credential name, like the old root
      { path: "/u/codepuppy-secrets", kind: "dir" }, { path: "/u/alpha-secrets", kind: "dir" },
      { path: "/u/codepuppy-mcp-secrets", kind: "dir" }, { path: "/u/alpha-mcp-secrets", kind: "dir" },
      { path: "/u/codepuppy.env", kind: "file" }, { path: "/u/alpha.env", kind: "file" },
      { path: "/u/codepuppy-auth.json", kind: "file" }, { path: "/u/alpha-auth.json", kind: "file" },
      { path: "/u/codepuppy-pkce.json", kind: "file" }, { path: "/u/alpha-pkce.json", kind: "file" },
      { path: "/u/codepuppy-byok-keys.json", kind: "file" }, { path: "/u/alpha-byok-keys.json", kind: "file" },
      { path: "/runtime", kind: "dir" },
    ])
    expect(layout.tables).toEqual([
      { path: "/u/credentials/secrets", table: "secrets" }, { path: "/u/credentials/mcp", table: "connector-by-server" },
      { path: "/u/credentials/packages", table: "package-by-key" }, { path: "/runtime", table: "connector-by-run" },
    ])
  })

  test("reads regular files with their use; skips dot entries, symbolic links (named, not read) and files outside a connector directory; untabled stores are never opened", () => {
    const runtime = path.join(tmp, "runtime")
    const write = (file: string, value: string) => {
      fs.mkdirSync(path.dirname(file), { recursive: true })
      fs.writeFileSync(file, value)
    }
    write(path.join(tmp, "credentials/secrets", "CODEPUPPY_API_KEY"), "FAKE-platform\n")
    write(path.join(tmp, "credentials/secrets", ".CODEPUPPY_API_KEY.1.tmp"), "FAKE-half")
    write(path.join(tmp, "credentials/mcp", "alpha", "v-0000aaaa", "TOKEN"), "FAKE-alpha")
    write(path.join(tmp, "credentials/mcp", "stray"), "FAKE-stray")
    write(path.join(runtime, "1-run", "github-official", "v1", "TOKEN"), "FAKE-github")
    write(path.join(runtime, "loose"), "FAKE-loose")
    write(path.join(tmp, "elsewhere"), "FAKE-elsewhere")
    fs.symlinkSync(path.join(tmp, "elsewhere"), path.join(tmp, "credentials/mcp", "alpha", "v-0000aaaa", "LINKED"))
    write(path.join(tmp, "credentials/auth.json"), "FAKE-auth")
    write(path.join(tmp, "credentials/packages", "alpha", "tx", "TOKEN"), "FAKE-package")
    const logged: string[] = []
    const table = readCredentialTable(credentialLayout({ userDataPath: tmp, officialRuntimeParent: runtime }).tables, (line) => logged.push(line))
    expect(table).toEqual({
      [path.join(tmp, "credentials/packages", "alpha", "tx", "TOKEN")]: { value: "FAKE-package", use: { kind: "package", key: "alpha" } },
      [path.join(tmp, "credentials/secrets", "CODEPUPPY_API_KEY")]: { value: "FAKE-platform\n", use: { kind: "inline" } },
      [path.join(tmp, "credentials/mcp", "alpha", "v-0000aaaa", "TOKEN")]: { value: "FAKE-alpha", use: { kind: "connector", server: "alpha" } },
      [path.join(runtime, "1-run", "github-official", "v1", "TOKEN")]: { value: "FAKE-github", use: { kind: "connector", server: "github-official" } },
    })
    expect(logged).toEqual([`credential store: symbolic link entry not read: ${path.join(tmp, "credentials/mcp", "alpha", "v-0000aaaa", "LINKED")}`])
  })

  test("a missing store directory has no entries; an unlistable store and an unreadable entry are absent and named (amendment 1), never thrown", () => {
    expect(readCredentialTable(credentialLayout({ userDataPath: path.join(tmp, "nowhere") }).tables)).toEqual({})
    fs.mkdirSync(path.join(tmp, "credentials"), { recursive: true })
    fs.writeFileSync(path.join(tmp, "credentials/secrets"), "not a directory")
    const locked = path.join(tmp, "credentials/mcp", "alpha", "v-0000aaaa", "TOKEN")
    fs.mkdirSync(path.dirname(locked), { recursive: true })
    fs.writeFileSync(locked, "FAKE-locked")
    fs.writeFileSync(path.join(path.dirname(locked), "OK"), "FAKE-ok")
    fs.chmodSync(locked, 0o000)
    const logged: string[] = []
    try {
      expect(readCredentialTable(credentialLayout({ userDataPath: tmp }).tables, (line) => void logged.push(line))).toEqual({
        [path.join(path.dirname(locked), "OK")]: { value: "FAKE-ok", use: { kind: "connector", server: "alpha" } },
      })
    } finally {
      fs.chmodSync(locked, 0o600)
    }
    expect(logged).toEqual([
      `credential store: cannot list ${path.join(tmp, "credentials/secrets")} (ENOTDIR) — its entries are treated as absent`,
      `credential store: cannot read ${locked} (EACCES) — treated as absent`,
    ])
  })
})

// DESIGN-stored-credentials-fence §4.3 T2:续期热写之后把整表推给 sidecar;推送失败按结构性重启。
describe("applyPlatformCredentialsHot —— T2 推送", () => {
  test("写入与回读摘要都通过之后推一次;推送抛 ⇒ needs-structural;还没 fork 过 ⇒ 不写也不推", () => {
    const forked = new Set(syncSecretFiles(tmp, { CODEPUPPY_API_KEY: "FAKE-1" }).written)
    let pushed = 0
    expect(applyPlatformCredentialsHot(tmp, { CODEPUPPY_API_KEY: "FAKE-2" }, forked, () => void pushed++)).toBe("applied")
    expect(pushed).toBe(1)
    expect(fs.readFileSync(secretFilePath(tmp, "CODEPUPPY_API_KEY"), "utf8")).toBe("FAKE-2")
    expect(applyPlatformCredentialsHot(tmp, { CODEPUPPY_API_KEY: "FAKE-3" }, forked, () => {
      throw new Error("channel gone")
    })).toBe("needs-structural")
    expect(applyPlatformCredentialsHot(tmp, { CODEPUPPY_API_KEY: "FAKE-4" }, undefined, () => void pushed++)).toBe("applied")
    expect(pushed).toBe(1)
  })
})

// Retried R1 renames may leave these files beside credentials/; they remain main-only.
test("unmigrated preserved credentials remain in the deny-read/write fence", () => {
  const layout = credentialLayout({ userDataPath: tmp })
  for (const name of ["codepuppy-auth.json", "codepuppy-byok-keys.json", "codepuppy.env"])
    expect(layout.fence).toContainEqual({ path: path.join(tmp, name), kind: "file" })
})
