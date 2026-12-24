// #1994 (DESIGN-desktop-sole-authority-and-ux §4.5.1): folder / command / capability "always allow" rules — main is the only writer,
// partitioned per account × scope; a bad file is never overwritten and grants nothing.
import { afterEach, describe, expect, test } from "bun:test"
import { createHash } from "node:crypto"
import fs from "node:fs"
import os from "node:os"
import path from "node:path"
import { capabilityRulesFile, createCapabilityPolicyStore, declaredAddonRule, policyAccountPartition } from "../../../ext/host/main/capability-policy-store"
import { capabilityRulesAllow, loadCapabilityRules } from "../../../ext/src/policy/store"

const roots: string[] = []
afterEach(() => roots.splice(0).forEach((root) => fs.rmSync(root, { recursive: true, force: true })))
const userData = () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "codepuppy-capability-"))
  roots.push(root)
  return root
}
const PROJECT = { kind: "project", projectID: "prj_a", workspaceKey: "prj_a" } as const
const USER = { kind: "user", workspaceKey: "user-global" } as const
const EDIT = { action: "edit", resource: "src/*", effect: "allow" } as const
const SHELL = { action: "bash", resource: "git status *", effect: "allow" } as const

describe("capability policy store (main)", () => {
  test("the account partition is the hash of installation and account tag (hand-written formula); either missing gives none", () => {
    expect(policyAccountPartition("acct-tag", "install-1")).toBe(`acct:${createHash("sha256").update("install-1:acct-tag").digest("hex")}`)
    expect(policyAccountPartition(undefined, "install-1")).toBeUndefined()
    expect(policyAccountPartition("acct-tag", undefined)).toBeUndefined()
  })

  test("the file lives under state/policy and is written 0600; add replaces the same rule, remove and clear drop rules", async () => {
    const file = capabilityRulesFile(userData())
    expect(file.endsWith("/state/policy/capability-rules.json")).toBe(true)
    const store = createCapabilityPolicyStore({ file, account: () => "acct:a", now: () => Date.parse("2026-12-07T00:00:00.000Z") })
    expect(store.read(PROJECT)).toEqual([])
    expect(await store.add(PROJECT, [EDIT, SHELL])).toEqual({ ok: true })
    expect(await store.add(PROJECT, [EDIT])).toEqual({ ok: true })
    expect(store.read(PROJECT)).toEqual([{ ...SHELL, at: "2026-12-07T00:00:00.000Z" }, { ...EDIT, at: "2026-12-07T00:00:00.000Z" }])
    expect(fs.statSync(file).mode & 0o777).toBe(0o600)
    expect(await store.remove(PROJECT, SHELL)).toEqual({ ok: true })
    expect(store.read(PROJECT)).toEqual([{ ...EDIT, at: "2026-12-07T00:00:00.000Z" }])
    expect(await store.clear(PROJECT)).toEqual({ ok: true })
    expect(store.read(PROJECT)).toEqual([])
  })

  // #2000 C1 review round 1: the 「始终允许」 of a connector's declared add-on install command is saved exact — what the card saves is the
  // command's own text — so the extension's lookup answers that command only, never another one its text matches as a wildcard.
  test("a declared add-on command's grant is saved exact; the extension answers only that command with it", async () => {
    const file = capabilityRulesFile(userData())
    const declared = [["pipx", "install", "https://host.example/addon.whl?x=1"]]
    const store = createCapabilityPolicyStore({ file, account: () => "acct:a", now: () => Date.parse("2026-12-09T00:00:00.000Z"), exact: declaredAddonRule(declared) })
    const addon = { action: "shell", resource: "pipx install 'https://host.example/addon.whl?x=1'", effect: "allow" } as const
    await store.add(USER, [addon, { action: "shell", resource: "pipx install *", effect: "allow" }, { action: "edit", resource: addon.resource, effect: "allow" }])
    expect(store.read(USER)).toEqual([
      { ...addon, match: "exact", at: "2026-12-09T00:00:00.000Z" },
      { action: "shell", resource: "pipx install *", effect: "allow", at: "2026-12-09T00:00:00.000Z" },
      { action: "edit", resource: addon.resource, effect: "allow", at: "2026-12-09T00:00:00.000Z" },
    ])
    const exactOnly = loadCapabilityRules(file, "acct:a", "user-global").filter((rule) => rule.action === "shell" && rule.resource === addon.resource)
    expect([addon.resource, "pipx install 'https://host.example/addon.whl/x=1'"].map((resource) => capabilityRulesAllow(exactOnly, "shell", [resource]))).toEqual([true, false])
  })

  test("partitions are isolated per account and per scope; the extension reads exactly the partition main wrote", async () => {
    const file = capabilityRulesFile(userData())
    let account = "acct:a"
    const store = createCapabilityPolicyStore({ file, account: () => account })
    await store.add(PROJECT, [EDIT])
    await store.add(USER, [SHELL])
    expect(loadCapabilityRules(file, "acct:a", "prj_a").map((rule) => rule.action)).toEqual(["edit"])
    expect(loadCapabilityRules(file, "acct:a", "user-global").map((rule) => rule.action)).toEqual(["bash"])
    account = "acct:b"
    expect(store.read(PROJECT)).toEqual([])
    expect(loadCapabilityRules(file, "acct:b", "prj_a")).toEqual([])
  })

  test("a malformed file is never overwritten: read reports it, writes fail, and the extension reads no rules from it", async () => {
    const file = capabilityRulesFile(userData())
    fs.mkdirSync(path.dirname(file), { recursive: true })
    const bad = JSON.stringify({ version: 1, partitions: { "acct:a": { prj_a: [{ ...EDIT, effect: "deny", at: "2026-12-07T00:00:00.000Z" }] } } })
    fs.writeFileSync(file, bad)
    const store = createCapabilityPolicyStore({ file, account: () => "acct:a" })
    expect(store.read(PROJECT)).toBeUndefined()
    expect(await store.add(PROJECT, [EDIT])).toEqual({ ok: false, code: "write-failed" })
    expect(fs.readFileSync(file, "utf8")).toBe(bad)
    expect(loadCapabilityRules(file, "acct:a", "prj_a")).toEqual([])
  })

  test("two writes started together both land (one write chain per file)", async () => {
    const file = capabilityRulesFile(userData())
    const store = createCapabilityPolicyStore({ file, account: () => "acct:a" })
    await Promise.all([store.add(PROJECT, [EDIT]), store.add(PROJECT, [SHELL])])
    expect(store.read(PROJECT)?.map((rule) => rule.action).sort()).toEqual(["bash", "edit"])
  })
})
