#!/usr/bin/env bun

import { createHash } from "node:crypto"
import { existsSync, rmSync } from "node:fs"
import { dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"

// #754: every git call below targets a *sibling* repository, so none of them may inherit this
// repository's git environment. `git push` exports GIT_DIR into the hook process and GIT_DIR beats
// `-C` — see git-cross-repo.ts for the measurement and why the variable list is git's, not ours.
import { gitInRepository } from "./git-cross-repo"
import { generateContractTypes } from "./generate-contract-types"

// One entry per upstream contract publisher (#1895: SPEC-desktop-cloud-standardization AC-03 — exactly two
// lock files, one per producer repository). Each pins an immutable commit and owns its own lock file and
// vendor subtree. Bytes are read with `git show <commit>:<path>` from a checkout of the producer (located by
// `sourceEnv`, else the sibling defaults), so a dirty or moved checkout can never leak into the lock; the
// vendored path equals the repository-relative path. `--check` (the merge gate) re-hashes the vendored bytes
// against the lock and, when the producer checkout is present, against the pinned upstream bytes too.
//
// History of the five capability-scoped pins this replaces (video #1775, wire bundle #640/#400/#1686/#1851/
// #1847, model catalog #681/#1556/#1754, cloud MCP tools list #1568, web #23/#283/#1853) is in git history;
// ADR-039's "each catalog generation rides its own pin" is now expressed by per-contract versions inside one
// pin, not by separate lock files.
const UPSTREAMS = [
  {
    // #1895: alpha-platform main after the Phase 1 producer batch — ApiErrorV1, CloudJobSseEventV1, the
    // sync tool results, ModelCatalogV4 and ByokCatalogV2 catalog_version 7 (context_window + positive
    // max_output_tokens on every model). #1896: alpha-platform#652 — `GET /v1/models` serves ModelCatalogV4
    // only (root `edition`) and publishes the V3 shape as a V4 negative fixture; V3 is no longer vendored.
    // #1897: the sync `POST /v1/tools/image_generate` result (`ImageGenerationResultV1`, one `art_tool_`
    // artifact) and the `/mcp` tool list with `image_generate`; the async image pipeline is retired.
    repo: "impharaon/alpha-platform",
    commit: "f54a3ee2ed91c8260670e4da7121fc47b3735afd",
    lock: "alpha-platform.lock.json",
    vendor: "vendor/alpha-platform",
    sourceEnv: "CODEPUPPY_PLATFORM_CONTRACT_SOURCE",
    sourceDefault: "../alpha-platform",
    sourceFallback: "../../../alpha-platform",
    files: [
      "contracts/v1/alpha-wire-contracts.schema.json",
      "contracts/v1/artifact-descriptor.schema.json",
      "contracts/v1/limits.json",
      "contracts/v1/cloud-pipeline-registry.json",
      "contracts/config/environments.v1.json",
      "contracts/config/environments.v1.schema.json",
      "contracts/config/limits.v1.json",
      "contracts/config/limits.v1.schema.json",
      "contracts/v1/fixtures/producer/artifact-list.json",
      "contracts/v1/fixtures/producer/cloud-job-accepted.json",
      "contracts/v1/fixtures/producer/cloud-job-cancel-result.json",
      "contracts/v1/fixtures/producer/cloud-job-request.json",
      "contracts/v1/fixtures/producer/cloud-job-status.json",
      "contracts/v1/fixtures/producer/cloud-job-status-cancelling.json",
      "contracts/v1/fixtures/producer/ledger-page.json",
      "contracts/v1/fixtures/producer/account-status.json",
      "contracts/v1/fixtures/consumers/alpha-code-224/cloud-and-artifact.json",
      "contracts/v1/fixtures/consumers/alpha-web-22/platform-access-claims.json",
      "contracts/v1/fixtures/invalid/artifact-inline-content.json",
      "contracts/v1/fixtures/invalid/cloud-idempotency-key-charset.json",
      "contracts/v1/fixtures/invalid/cloud-idempotency-key-trailing-newline.json",
      "contracts/v1/fixtures/invalid/cloud-missing-idempotency-key.json",
      "contracts/v1/fixtures/invalid/cloud-missing-version.json",
      "contracts/v1/fixtures/invalid/cloud-unknown-field.json",
      "contracts/v1/fixtures/limits/envelope-max-exact.json",
      "contracts/v1/fixtures/limits/envelope-max-plus-one.json",
      "contracts/v1/fixtures/limits/payload-max-exact.json",
      "contracts/v1/fixtures/limits/payload-max-plus-one.json",
      "contracts/v1/video-understanding.schema.json",
      "contracts/v1/fixtures/video-understanding/input.json",
      "contracts/v1/fixtures/video-understanding/result.json",
      "contracts/v1/fixtures/video-understanding/job-inline.json",
      "contracts/v1/fixtures/video-understanding/job-artifact.json",
      "contracts/v1/fixtures/video-understanding/models-test-price.json",
      "contracts/v1/fixtures/video-understanding/input-unknown-model.json",
      "contracts/v1/fixtures/video-understanding/input-unknown-field.json",
      "contracts/v1/fixtures/video-understanding/result-negative-usage.json",
      "contracts/v1/fixtures/video-understanding/models-missing-price.json",
      // The negative fixture (a previous-generation catalog, `expect: "invalid"`) keeps "reject the old
      // shape" on the producer's own bytes rather than a hand-written stand-in.
      "contracts/v4/model-catalog.schema.json",
      "contracts/v4/fixtures/producer/model-catalog.json",
      "contracts/v4/fixtures/invalid/v3-shaped-catalog.json",
      "contracts/v2/byok-catalog.schema.json",
      "contracts/v2/fixtures/producer/byok-catalog.json",
      // The cloud MCP `tools/list` payload recorded from the production server: the platform's external MCP vocabulary
      // (ui-mac `src/main/fixtures/cloud-mcp-tools.ts`; the desktop itself stopped connecting to it in #1897, ADR-055).
      "packages/gateway/test/fixtures/mcp-legacy-tools-list.json",
    ],
  },
  {
    // alpha-web publishes the consumer fixtures and schemas for alpha-code's web-owned surfaces. The account
    // summary vectors are consumed by the shipped decoder (codepuppy-web-contract-fixtures.test.ts); #1895 adds
    // the chat-archive request/response schemas and the catalog-channels trust/metadata/snapshot schemas.
    repo: "impharaon/alpha-web",
    commit: "c57db7a2eb79ab4fd3033c8bebb840a3131e7bc1",
    lock: "alpha-web.lock.json",
    vendor: "vendor/alpha-web",
    sourceEnv: "CODEPUPPY_WEB_CONTRACT_SOURCE",
    sourceDefault: "../alpha-web",
    sourceFallback: "../../../alpha-web",
    files: [
      "contracts/web-identity/fixtures/consumers/alpha-code/endpoint-discovery.json",
      "contracts/web-account/fixtures/consumers/alpha-code/account-summary.json",
      "contracts/web-account/account-summary.v1.schema.json",
      "contracts/web-account/testvectors/vectors.json",
      "contracts/web-account/testvectors/account-summary.active.valid.json",
      "contracts/web-account/testvectors/account-summary.none.valid.json",
      "contracts/web-account/testvectors/account-summary.in-debt.valid.json",
      "contracts/web-account/testvectors/account-summary.small-credit.valid.json",
      "contracts/web-account/testvectors/account-summary.future-version.json",
      "contracts/web-account/testvectors/account-summary.unknown-key.json",
      "contracts/web-account/testvectors/account-summary.nested-unknown-key.json",
      "contracts/web-account/testvectors/account-summary.string-balance.json",
      "contracts/web-account/testvectors/account-summary.fractional-balance.json",
      "contracts/web-account/testvectors/account-summary.null-balance.json",
      "contracts/web-account/testvectors/account-summary.fractional-usage.json",
      "contracts/web-account/testvectors/account-summary.status-mismatch.json",
      "contracts/web-account/testvectors/account-summary.dev-bypass-status.json",
      "contracts/web-account/testvectors/account-summary.null-renews-at.json",
      "contracts/web-account/testvectors/account-summary.bad-date.json",
      "contracts/web-account/testvectors/account-summary.wrong-schema-id.json",
      "contracts/web-chat-archive/turn-upload-request.v1.schema.json",
      "contracts/web-chat-archive/turn-upload-response.v1.schema.json",
      "contracts/web-chat-archive/keywords-response.v1.schema.json",
      "contracts/catalog-channels/trust.v1.schema.json",
      "contracts/catalog-channels/channel-metadata.v1.schema.json",
      "contracts/catalog-channels/snapshot.v1.schema.json",
      // Producer-published valid samples: the tier gate (contract-tiers.test.ts) proves on the producer's own
      // bytes that the strict contracts reject an added field, instead of a hand-written stand-in.
      "contracts/web-chat-archive/fixtures/consumers/alpha-code/turn-upload-request.json",
      "contracts/web-chat-archive/fixtures/consumers/alpha-code/turn-upload-response.json",
      "contracts/web-chat-archive/fixtures/consumers/alpha-code/keywords-response.json",
      "contracts/catalog-channels/testvectors/trust.json",
      "contracts/catalog-channels/testvectors/stable.json",
      "contracts/catalog-channels/testvectors/snapshot.json",
    ],
  },
] as const

const packageRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..")
const repositoryRoot = resolve(packageRoot, "../..")
const check = process.argv.includes("--check")
const GENERATED_TYPES = "src/types.generated.ts"

const sha256 = (data: Uint8Array) => createHash("sha256").update(data).digest("hex")
const sourceRootOf = (upstream: (typeof UPSTREAMS)[number]) => {
  const explicit = process.env[upstream.sourceEnv]
  if (explicit) return resolve(repositoryRoot, explicit)
  const primary = resolve(repositoryRoot, upstream.sourceDefault)
  return existsSync(primary) ? primary : resolve(repositoryRoot, upstream.sourceFallback)
}
const sourceBytes = (upstream: (typeof UPSTREAMS)[number], sourceRoot: string, path: string) => {
  const result = gitInRepository(sourceRoot, ["show", `${upstream.commit}:${path}`])
  if (result.exitCode !== 0)
    throw new Error(`cannot read pinned source ${upstream.repo}@${upstream.commit}:${path}: ${result.stderr.toString().trim()}`)
  return new Uint8Array(result.stdout)
}
const requireExactCommit = (upstream: (typeof UPSTREAMS)[number], sourceRoot: string) => {
  const resolved = gitInRepository(sourceRoot, ["rev-parse", `${upstream.commit}^{commit}`])
  if (resolved.exitCode !== 0 || resolved.stdout.toString().trim() !== upstream.commit)
    throw new Error(`required producer commit does not resolve exactly: ${upstream.repo}@${upstream.commit} in ${sourceRoot}`)
}
// The generated types are a pure function of the vendored schema bytes, so they are regenerated here and
// compared byte-for-byte under `--check` (C2: a hand edit or a forgotten regeneration turns the gate red).
const generatedTypes = () => generateContractTypes(resolve(packageRoot, "vendor"))

if (check) {
  for (const upstream of UPSTREAMS) {
    const vendorRoot = resolve(packageRoot, upstream.vendor)
    const sourceRoot = sourceRootOf(upstream)
    const hasStagedSource = existsSync(sourceRoot)
    // #769: CI runs from a bare checkout where the producer repositories structurally do not exist (one of
    // them is private, and fork PRs get no secrets), so a missing checkout DEGRADES the check — loudly —
    // instead of failing it. `vendor` (the writing side) still hard-fails without provenance.
    if (hasStagedSource) requireExactCommit(upstream, sourceRoot)
    const lock = (await Bun.file(resolve(packageRoot, upstream.lock)).json()) as {
      repo?: unknown
      commit?: unknown
      files?: Array<{ path?: unknown; sha256?: unknown }>
    }
    if (lock.repo !== upstream.repo || lock.commit !== upstream.commit)
      throw new Error(`contract lock does not resolve to the approved immutable commit: ${upstream.lock}`)
    if (!Array.isArray(lock.files) || lock.files.length !== upstream.files.length)
      throw new Error(`contract lock file set differs from the approved vendor set: ${upstream.lock}`)
    for (const path of upstream.files) {
      const entry = lock.files.find((candidate) => candidate.path === path)
      if (!entry || typeof entry.sha256 !== "string") throw new Error(`contract lock is missing ${path}`)
      const vendored = new Uint8Array(await Bun.file(resolve(vendorRoot, path)).arrayBuffer())
      if (sha256(vendored) !== entry.sha256) throw new Error(`vendored contract hash mismatch: ${path}`)
      if (!hasStagedSource) continue
      if (sha256(sourceBytes(upstream, sourceRoot, path)) !== entry.sha256)
        throw new Error(`staged contract hash mismatch: ${path}`)
    }
    // Only claim what this run verified: with a producer checkout the three-way comparison (lock ↔ vendored
    // bytes ↔ pinned upstream bytes) holds; without one, "these bytes come from that commit" is only the
    // lock's claim, and the output must say so.
    if (hasStagedSource) {
      console.log(
        `verified ${upstream.files.length} contract artifacts from ${upstream.repo}@${upstream.commit}` +
          ` (lock + staged upstream bytes)`,
      )
      continue
    }
    const degraded =
      `checked ${upstream.files.length} contract artifacts against ${upstream.lock}` +
      ` — lock ↔ vendored bytes OK; PROVENANCE NOT VERIFIED this run` +
      ` (no staged checkout of ${upstream.repo}@${upstream.commit}; these bytes are not proven to come from it)`
    console.log(degraded)
    if (process.env.GITHUB_ACTIONS === "true")
      console.log(`::warning title=PROVENANCE NOT VERIFIED (${upstream.repo})::${degraded}`)
  }
  const current = existsSync(resolve(packageRoot, GENERATED_TYPES))
    ? await Bun.file(resolve(packageRoot, GENERATED_TYPES)).text()
    : ""
  if (current !== generatedTypes())
    throw new Error(`${GENERATED_TYPES} is stale or hand-edited; run \`bun run vendor\` to regenerate it`)
  console.log(`verified ${GENERATED_TYPES} matches the vendored schemas`)
  process.exit(0)
}

for (const upstream of UPSTREAMS) {
  const sourceRoot = sourceRootOf(upstream)
  if (!existsSync(sourceRoot)) throw new Error(`required producer checkout is unavailable: ${sourceRoot}`)
  requireExactCommit(upstream, sourceRoot)
  const vendorRoot = resolve(packageRoot, upstream.vendor)
  // The vendor subtree is owned by its lock: files the lock no longer lists must not linger as unverified bytes.
  rmSync(vendorRoot, { recursive: true, force: true })
  const files = [] as Array<{ path: string; sha256: string }>
  for (const path of upstream.files) {
    const data = sourceBytes(upstream, sourceRoot, path)
    if (path.endsWith(".json")) JSON.parse(new TextDecoder().decode(data))
    await Bun.write(resolve(vendorRoot, path), data, { createPath: true })
    files.push({ path, sha256: sha256(data) })
  }
  await Bun.write(
    resolve(packageRoot, upstream.lock),
    `${JSON.stringify({ repo: upstream.repo, commit: upstream.commit, files }, null, 2)}\n`,
  )
  console.log(`vendored ${files.length} contract artifacts from ${upstream.repo}@${upstream.commit}`)
}
await Bun.write(resolve(packageRoot, GENERATED_TYPES), generatedTypes())
console.log(`generated ${GENERATED_TYPES}`)
