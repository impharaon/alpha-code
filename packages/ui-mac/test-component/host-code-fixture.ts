import { mkdtempSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { convertPluginTree, pluginTreeDigest, sha256Hex } from "@codepuppy/kernel"
import { captureFixture } from "../../ext/test-fixtures/plugin-helper/fixture"
import { openPackagesStore } from "../src/main/packages-store/index"
import { installPackage } from "../src/main/packages-store/packages"
import { extensionRuntimeSnapshot } from "../src/main/packages-store/snapshot"
import { prepareHostCode } from "../src/main/host-code-prepare"
import { createHostCodeSupervisor } from "../src/main/host-code-supervisor"
import type { HostCodeBeginRequest } from "../../ext/host/shared/host-code"

// Actual superpowers Git capture; provenance: test-fixtures/plugin-helper/opencode/provenance.json.
export async function createHostCodeFixture(serverSource?: string) {
  const root = mkdtempSync(join(tmpdir(), "host-code-checkpoints-"))
  const store = openPackagesStore({
    userDataPath: root,
    pluginDataHome: join(root, "data"),
    credentialPush: async () => {},
    runtimeSnapshot() {},
    engineProjection() {},
    projectProjection() {},
    engineReload() {},
    log() {},
  })
  store.recover()
  const close = async () => {
    await store.mutate(
      "uninstall",
      async () => {},
      (db) => {
        db.prepare("DELETE FROM packages").run()
        return { value: undefined, afterCommit: [{ kind: "gc" }] }
      },
    )
    await store.close()
    rmSync(root, { recursive: true, force: true })
  }
  const capture = await captureFixture("superpowers", {}, "opencode")
  const converted = await convertPluginTree(capture, {
    id: "opencode:superpowers",
    ownership: { authored: "obra", curated: false, distributed: "third-party", supportTier: "community" },
  })
  if (converted.package.materialization !== "copy") throw Error("copy expected")
  const entry = converted.package.entries.find((item) => item.kind === "opencode-plugin")!
  const replacement = serverSource === undefined ? undefined : new TextEncoder().encode(serverSource)
  const tree = converted.package.tree.map((node) =>
    replacement && node.path === entry.sourcePath
      ? {
          kind: "file" as const,
          path: node.path,
          mode: 0o644,
          bytes: replacement.length,
          digest: `sha256:${sha256Hex(replacement)}` as const,
        }
      : node,
  )
  const captured = { ...converted.package, tree, treeDigest: pluginTreeDigest(tree) }
  const readFile = async (file: string) =>
    replacement && file === entry.sourcePath
      ? replacement
      : (converted.replacements.get(file) ?? capture.readFile(file))
  const prepared = await prepareHostCode({ manifest: captured, readFile }, join(root, "prepare"))
  const clock = { value: Date.parse("2026-12-01T00:00:00Z") }
  const decisions: string[] = [],
    killed: number[] = []
  const create = () =>
    createHostCodeSupervisor({
      store,
      userDataPath: root,
      now: () => clock.value,
      changed() {},
      failed: (_, decision) => {
        decisions.push(decision)
      },
      log() {},
    })
  const supervisor = create()
  supervisor.start("interactive", 1, () => {
    killed.push(1)
  })
  const add = async (name = "first", consent = true, code?: string): Promise<HostCodeBeginRequest> => {
    const bytes = code === undefined ? undefined : new TextEncoder().encode(code)
    const changedTree = captured.tree.map((node) =>
      bytes && node.path === entry.sourcePath
        ? {
            kind: "file" as const,
            path: node.path,
            mode: 0o644,
            bytes: bytes.length,
            digest: `sha256:${sha256Hex(bytes)}` as const,
          }
        : node,
    )
    const manifest = {
      ...captured,
      id: `opencode:${name}`,
      name,
      tree: changedTree,
      treeDigest: pluginTreeDigest(changedTree),
    }
    const currentReadFile = async (file: string) => (bytes && file === entry.sourcePath ? bytes : readFile(file))
    const currentPrepared =
      code === undefined
        ? prepared
        : await prepareHostCode({ manifest, readFile: currentReadFile }, join(root, "prepare-" + name))
    await installPackage(store, root, {
      manifest,
      readFile: currentReadFile,
      scope: "global",
      hostCode: currentPrepared,
      ...(consent ? { grants: ["host-code"] } : {}),
    })
    return {
      type: "host-code.begin",
      requestId: name,
      packageId: manifest.id,
      scopeKey: "",
      entryId: manifest.entries.find((item) => item.kind === "opencode-plugin")!.id,
      directory: root,
      digest: {
        kind: "pinned",
        runtimeDigest: store.read((db) =>
          String(
            db
              .prepare(
                "SELECT runtime_digest FROM components c JOIN packages p ON p.pkg=c.pkg WHERE p.package_id=? AND kind='opencode-plugin'",
              )
              .get(manifest.id)!.runtime_digest,
          ),
        ) as `sha256:${string}`,
      },
    }
  }
  const rows = () =>
    store.read((db) =>
      db
        .prepare(
          "SELECT p.package_id,c.crash_count,c.tripped_at,c.trip_reason FROM packages p JOIN components c ON p.pkg=c.pkg WHERE c.kind='opencode-plugin' ORDER BY p.pkg",
        )
        .all(),
    )
  const phases = () =>
    store.read((db) => db.prepare("SELECT attempt_id,phase FROM host_code_attempts ORDER BY rowid").all())
  const begin = async (request: HostCodeBeginRequest) => {
    const begun = await supervisor.begin("interactive", 1, request)
    if (!begun.ok) throw Error(begun.code)
    return begun.attemptId
  }
  const settle = (attemptId: string) =>
    supervisor.settle("interactive", 1, {
      type: "host-code.settle",
      requestId: "settle",
      attemptId,
      phase: "setup-complete",
    })
  const phase = (attemptId: string, phase: string) =>
    store.mutate(
      "host-code-attempt",
      async () => {},
      (db) => {
        db.prepare("UPDATE host_code_attempts SET phase=? WHERE attempt_id=?").run(phase, attemptId)
        return { value: undefined, afterCommit: [] }
      },
    )
  const snapshot = () => store.read((db) => extensionRuntimeSnapshot(db, root, join(root, "data")))
  return {
    root,
    store,
    supervisor,
    create,
    close,
    snapshot,
    clock,
    decisions,
    killed,
    add,
    begin,
    settle,
    phase,
    rows,
    phases,
  }
}
