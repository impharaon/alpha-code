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
import { mkdirSync, readFileSync, statSync, writeFileSync } from "node:fs"
import { join, resolve } from "node:path"
import { parseArgs } from "node:util"
import { finalizeLauncherSignatures } from "../../packages/ext/host/shared/connector-launchers-manifest.ts"
import { finalizeCuaSignatures } from "../../packages/ext/scripts/cua-runtime-artifacts.ts"
import { finalizeVideoSignatures } from "../../packages/ext/scripts/video-runtime-artifacts.ts"
import { runtimeManifest } from "../native-package/build-candidate"
import { bundleFiles } from "../native-package/bundle-files"
import { BILL_NAME, RUNTIME_MANIFEST, SBOM_FILE, appBundle, bundleDigest, engineDirectory, executable } from "../native-package/candidate"
import { openCandidate, type Candidate, type Opened } from "../native-package/detached"
import { repository } from "../native-package/engine-runtime"
import { publishedTrust } from "../native-package/release"
import { billedLocks, buildSbom } from "../native-package/sbom"
import { checkServices } from "../native-package/services"
import { describe, makeImage } from "./offered"
import { macSigning, signAll, signatureProblems } from "./signatures"
import { AD_HOC, TOOLS, ask, carryOut, named, releaseFolder, type Package, type Tools } from "./steps"

/** How a candidate is opened and its services are checked: all that is asked of either stands in `scripts/native-package`. */
interface Checks {
  open(bundle: string): Pick<Opened, "candidate" | "runtime" | "manifest">
  services(engine: string): Promise<void>
}
const CHECKS: Checks = { open: openCandidate, services: checkServices }

export async function sign(input: { candidate: string; release: string; identity: string }, tools: Tools = TOOLS, checks: Checks = CHECKS) {
  const { release, identity } = input
  const { channel } = JSON.parse(readFileSync(join(input.candidate, "candidate.json"), "utf8")) as Candidate
  const given = join(input.candidate, appBundle(channel))
  // Throws for another application than the one `candidate.json` speaks of, and for one of which a file changed.
  const { candidate, runtime, manifest } = checks.open(given)
  const of: Package = { version: candidate.version, buildId: candidate.buildId, channel, commit: candidate.sourceCommit, identity, dryRun: identity === AD_HOC }
  if (!of.dryRun && candidate.modified.length > 0) throw new Error(`the candidate was built with changes in no commit: ${candidate.modified.join(", ")}`)
  return carryOut(release, "sign", of, candidate.bundleSha256, tools, async (into, facts) => {
    const app = join(into, appBundle(channel))
    const engine = engineDirectory(app)
    const { publishedAt } = manifest as { publishedAt: string }
    ask(tools, "copying the candidate", "cp", "-Rc", given, into)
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

    const files = bundleFiles(app)
    const beside = join(into, "release")
    mkdirSync(beside)
    makeImage(app, beside, tools)
    const described = await describe({ app, into: beside, of, publishedAt, trust: publishedTrust() }, tools)
    const signed = {
      ...candidate,
      desktopBytes: statSync(executable(app)).size,
      bundleBytes: files.reduce((sum, file) => sum + file.bytes.length, 0),
      files: files.length,
      bundleSha256: bundleDigest(files),
      sbom: { components: described.sbom.componentCount, sha256: described.sbom.sha256 },
      manifest: { keyId: described.keyId, testKey: true },
      macSigning: macSigning(app, tools),
    }
    writeFileSync(join(into, "candidate.json"), `${JSON.stringify(signed, null, 2)}\n`)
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
