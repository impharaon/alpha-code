// Child-process fixture for the store's actual durable boundaries. Only disposable test roots enter here.
import { chmodSync, mkdirSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { openPackagesStore } from "./index"
import { layoutPaths } from "../../../../ext/host/main/user-data-layout"
import { materializePackageTree, recordPackageFiles } from "./trees"
import { sha256Hex, type TreeNode } from "@codepuppy/kernel"

const root = process.argv[2]!
const phase = process.argv[3]!
const paths = layoutPaths(root)
const crash = (at: string) => { if (phase === at) process.kill(process.pid, "SIGKILL") }
const bytes = new TextEncoder().encode("package transaction fixture\n")
const tree: TreeNode[] = [{ kind: "file", path: "program", mode: 0o755, bytes: bytes.length, digest: `sha256:${sha256Hex(bytes)}` }]
let installations = 0
const store = openPackagesStore({ userDataPath: root, pluginDataHome: join(root, "engine-data"),
  credentialPush: async () => { crash("commit"); if (installations === 2) crash("reinstall") },
  runtimeSnapshot: (db) => {
    if (!db.prepare("SELECT * FROM packages").get()) return
    crash("after-commit")
    mkdirSync(paths.engine, { recursive: true })
    writeFileSync(paths.runtimeSnapshot, JSON.stringify({ committed: true }))
  }, engineProjection: (db) => {
    if (phase === "reinstall" && db.prepare("SELECT op FROM tx_log ORDER BY rowid DESC LIMIT 1").get()?.op === "uninstall") throw Error("Exit window before uninstall GC")
  }, projectProjection: () => {}, engineReload: () => {}, log: () => {},
})
store.recover()
const install = () => {
  installations++
  return store.mutate("install", async (tx) => {
  crash("begin")
  const secret = join(paths.packageSecrets, "key", tx.txId)
  crash("register-before")
  tx.registerSecretDir(secret)
  crash("register-after")
  mkdirSync(secret, { recursive: true, mode: 0o700 })
  crash("mkdir")
  writeFileSync(join(secret, "token"), "fixture-value", { mode: 0o600 })
  crash("secret")
  if (phase === "official") {
    for (const root of [paths.connectorSecrets, paths.connectors]) {
      const dir = join(root, "dbhub-readonly", tx.txId)
      tx.registerSecretDir(dir)
      mkdirSync(dir, { recursive: true, mode: 0o700 })
      writeFileSync(join(dir, root === paths.connectors ? "dbhub.toml" : "secret.enc"), "fixture", { mode: root === paths.connectors ? 0o400 : 0o600 })
      chmodSync(dir, 0o555)
    }
    crash("official")
  }
  mkdirSync(join(tx.dir, "sealed"))
  writeFileSync(join(tx.dir, "sealed", "file"), bytes, { mode: 0o444 })
  chmodSync(join(tx.dir, "sealed"), 0o555)
  crash("prepare")
  const materialized = await materializePackageTree({ tx, userDataPath: root, kind: "packages", tree, readFile: async () => bytes })
  crash("materialize")
  return { ...materialized, secret, txId: tx.txId }
}, (db, prepared) => {
  const pkg = db.prepare(`INSERT INTO packages (package_id,scope,scope_key,manifest_json,manifest_digest,materialization,content_digest,generation,desired_state,installed_at,updated_at)
    VALUES ('created:crash','global','','{"risk":{"hostCode":false}}','manifest','copy',?,1,'enabled','now','now') RETURNING pkg`).get(prepared.digest)!
  recordPackageFiles(db, prepared.digest, tree)
  db.prepare("INSERT INTO package_secrets VALUES (?,'token',?,?)").run(pkg.pkg!, join(prepared.secret, "token"), prepared.txId)
  return { value: undefined, afterCommit: [{ kind: "credential-push" }, { kind: "runtime-snapshot" }, { kind: "engine-projection" }, { kind: "gc" }] }
})
}
await install()
if (phase === "reinstall") {
  await store.mutate("uninstall", async () => {}, (db) => {
    db.prepare("DELETE FROM packages").run()
    return { value: undefined, afterCommit: [{ kind: "engine-projection" }, { kind: "gc" }] }
  })
  await install()
}
await store.close()
