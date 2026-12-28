#!/usr/bin/env bun
// Signed V2 snapshots are verified by the desktop channel consumer and the kernel, never reparsed here.
import { copyFileSync, mkdtempSync, readFileSync, existsSync, mkdirSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join, resolve } from "node:path"
import { ENVIRONMENTS } from "@codepuppy/contracts-consumer"
import { channelBaseUrl, channelStatePath, refreshChannelCatalog } from "../src/main/catalog-channels.ts"
import { openPackagesStore } from "../src/main/packages-store/index.ts"
import { seedCatalogBaseline } from "./catalog-baseline.ts"

// #1895:随包快照恒取 prod 的 web 域(环境注册表),不随运行这台机器的环境覆盖漂移。
const CHANNEL_BASE_URL = channelBaseUrl(ENVIRONMENTS.environments.prod.direct.web)
const index = process.argv.indexOf("--from-dir")
const checkout = index < 0 ? undefined : process.argv[index + 1]
if (index >= 0 && !checkout) throw Error("--from-dir requires a checkout containing public/catalog/v2")
const root = mkdtempSync(join(tmpdir(), "catalog-v2-snapshot-"))
const store = openPackagesStore({ userDataPath: root, pluginDataHome: join(root, "engine"), credentialPush: async () => {}, runtimeSnapshot: () => {}, engineProjection: () => {}, projectProjection: () => {}, engineReload: () => {}, log: () => {} })
store.recover()
try {
  const fetchImpl = checkout ? async input => {
    const url = new URL(String(input))
    if (url.origin !== new URL(CHANNEL_BASE_URL).origin || !url.pathname.startsWith("/catalog/v2/")) throw Error("Snapshot reference outside the catalog")
    const file = resolve(checkout, "public", "." + url.pathname)
    if (!file.startsWith(resolve(checkout, "public/catalog") + "/")) throw Error("Unsafe snapshot reference")
    return new Response(readFileSync(file))
  } : fetch
  // R-08: the verified in-repo snapshot is the rollback baseline; an older remote set is rejected, never written back.
  await seedCatalogBaseline(root, store, resolve(import.meta.dirname, "../../ext/resources/catalog-v2/snapshot.json"))
  const result = await refreshChannelCatalog(root, "stable", { fetchImpl, store, baseUrl: CHANNEL_BASE_URL })
  if (result.source !== "remote") throw Error(result.error ?? "Verified V2 snapshot unavailable")
  const directory = resolve(import.meta.dirname, "../../ext/resources/catalog-v2")
  mkdirSync(directory, { recursive: true })
  const target = join(directory, "snapshot.json")
  const metadata = resolve(import.meta.dirname, "../src/renderer/extensions/codepuppy-catalog.snapshot.json")
  const bytes = readFileSync(channelStatePath(root))
  const signedSet = text => JSON.stringify(JSON.parse(text), (key, value) => key === "fetchedAt" ? undefined : value)
  if (!existsSync(target) || !existsSync(metadata) || signedSet(readFileSync(target, "utf8")) !== signedSet(bytes.toString("utf8"))) {
    writeFileSync(target, bytes)
    writeFileSync(metadata, JSON.stringify({ version: result.version, packages: result.catalog.usable.length, sha256: result.sha256, snapshotDigest: result.snapshotDigest, source: CHANNEL_BASE_URL, fetchedAt: result.fetchedAt }, null, 2) + "\n")
  }
  // The native client is built without this package, so the same publication lies with it.
  copyFileSync(target, resolve(import.meta.dirname, "../../../codepuppy-desktop/apps/desktop/assets/catalog.json"))
  console.log(`Verified V2 snapshot ${result.version}: ${result.catalog.usable.length} packages`)
} finally { await store.close() }
