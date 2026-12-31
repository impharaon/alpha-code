#!/usr/bin/env bun
// The first step of a release: signs a copy of a built candidate.
//
//   CODEPUPPY_SIGN_IDENTITY="Developer ID Application: <name> (<team>)" \
//     bun scripts/native-release/sign.ts --candidate <…/native267> --release <folder outside the repository>
//
// `-` as the identity signs ad hoc, for a dry run of all steps. `<folder>/signed` is a candidate again, with a release of its own under a
// throwaway key, so what tries a candidate (`scripts/native-package/verify-*.ts`) tries the signed one as well. It has to: a signature
// makes other files of the programs, and the hardened runtime keeps things from them they could do before.
import { createHash } from "node:crypto"
import { mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs"
import { join, resolve } from "node:path"
import { parseArgs } from "node:util"
import { finalizeLauncherSignatures } from "../../packages/ext/host/shared/connector-launchers-manifest.ts"
import { finalizeCuaSignatures } from "../../packages/ext/scripts/cua-runtime-artifacts.ts"
import { finalizeVideoSignatures } from "../../packages/ext/scripts/video-runtime-artifacts.ts"
import { runtimeManifest } from "../native-package/build-candidate"
import { BILL_NAME, RUNTIME_MANIFEST, SBOM_FILE, appBundle, engineDirectory, type Channel } from "../native-package/candidate"
import { openCandidate, type Candidate, type Opened } from "../native-package/detached"
import { repository } from "../native-package/engine-runtime"
import { billedLocks, buildSbom } from "../native-package/sbom"
import { checkServices } from "../native-package/services"
import { asCandidate, makeImage } from "./offered"
import { signAll, signatureProblems } from "./signatures"
import { AD_HOC, TOOLS, apart, ask, carryOut, named, releaseFolder, type Package, type Tools } from "./steps"

/** How a candidate is opened and its services are checked: all that is asked of either stands in `scripts/native-package`. */
interface Checks {
  open(bundle: string): Pick<Opened, "candidate" | "runtime" | "manifest">
  services(engine: string): Promise<void>
}
const CHECKS: Checks = { open: openCandidate, services: checkServices }

export async function sign(input: { candidate: string; release: string; identity: string }, tools: Tools = TOOLS, checks: Checks = CHECKS) {
  apart(input.release, input.candidate)
  mkdirSync(input.release, { recursive: true })
  // What is signed is this copy, and it alone decides whether it is signed: a builder may put another candidate where it came from at any moment.
  const copy = mkdtempSync(join(input.release, ".candidate-"))
  try {
    const take = (...parts: string[]) => ask(tools, "copying the candidate", "cp", "-RHc", ...parts.map((part) => join(input.candidate, part)), copy)
    take("candidate.json")
    const { channel } = JSON.parse(readFileSync(join(copy, "candidate.json"), "utf8")) as Candidate
    take(appBundle(channel), "release")
    return await signCopy(copy, channel, input, tools, checks)
  } finally {
    rmSync(copy, { recursive: true, force: true })
  }
}

/** Signs the application of the candidate in the folder `copy`, which nobody else knows of. */
async function signCopy(copy: string, channel: Channel, { release, identity }: { release: string; identity: string }, tools: Tools, checks: Checks) {
  // Throws for another application than the one `candidate.json` speaks of, and for one of which a file changed.
  const { candidate, runtime, manifest } = checks.open(join(copy, appBundle(channel)))
  const of: Package = { version: candidate.version, buildId: candidate.buildId, channel, commit: candidate.sourceCommit, identity, dryRun: identity === AD_HOC }
  if (!of.dryRun && candidate.modified.length > 0) throw new Error(`the candidate was built with changes in no commit: ${candidate.modified.join(", ")}`)
  // It would tell its users that it is a local build, and a signature does not change what it says.
  if (!of.dryRun && candidate.origin !== "release") throw new Error(`the application does not call itself a release (candidate.json, origin: ${candidate.origin}). One for prod or beta does when it is built with CODEPUPPY_SIGN=1:
  CODEPUPPY_SIGN=1 bun scripts/native-package/build-candidate.ts --channel prod --out <folder outside the repository>`)
  return carryOut(release, "sign", of, candidate.bundleSha256, tools, async (into, facts) => {
    const app = join(into, appBundle(channel))
    const engine = engineDirectory(app)
    const { publishedAt } = manifest as { publishedAt: string }
    renameSync(join(copy, appBundle(channel)), app)
    facts.signed = await signAll(app, channel, identity, tools, async () => {
      // Every list that names a program by its digest is of the signed one. The order is that of the builder (`signPrograms`).
      finalizeLauncherSignatures(engine)
      finalizeVideoSignatures(engine)
      finalizeCuaSignatures(engine, "darwin")
      await checks.services(engine)
      const source = (path: string) => ask(tools, `reading ${path} of the candidate`, "git", "-C", repository, "show", `${runtime.sourceCommit}:${path}`)
      const repaired = runtime.repaired.map((file) => ({ ...file, sha256: createHash("sha256").update(readFileSync(join(engine, file.path))).digest("hex") }))
      const made = runtimeManifest(engine, { ...runtime, repaired }, source)
      writeFileSync(join(engine, RUNTIME_MANIFEST), `${JSON.stringify(made, null, 2)}\n`)
      const bill = buildSbom({ name: BILL_NAME, version: of.version, channel, timestamp: publishedAt, ...billedLocks(made, source), runtime: made })
      writeFileSync(join(app, "Contents/Resources", SBOM_FILE), bill)
    })
    const problems = signatureProblems(app, channel, identity, tools)
    if (problems.length > 0) return problems
    ask(tools, "checking the application as a whole", "codesign", "--verify", "--deep", "--strict", app)

    makeImage(app, join(into, "release"), tools)
    const signed = await asCandidate({ app, was: candidate, of, publishedAt }, tools)
    Object.assign(facts, { bundleSha256: signed.bundleSha256, publishedAt, macSigning: signed.macSigning })
    return []
  })
}

if (import.meta.main) {
  const { values } = parseArgs({ options: { candidate: { type: "string" }, release: { type: "string" } } })
  if (!values.candidate) throw new Error("--candidate names the folder of a built candidate")
  const identity = named("CODEPUPPY_SIGN_IDENTITY", `the certificate to sign with, or ${AD_HOC} for a dry run`)
  console.log(JSON.stringify(await sign({ candidate: resolve(values.candidate), release: releaseFolder(values.release), identity }), null, 2))
}
