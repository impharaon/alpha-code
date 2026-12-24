// The CycloneDX 1.6 bill of a native candidate (design E2): every crate `Cargo.lock` pins and every file of the packaged
// engine, each with its digest. The same inputs give the same bytes: nothing of the time or the machine of a build is in it.
import { createHash } from "node:crypto"
import type { BuildId, SdkMode } from "./builds"

export interface RuntimeManifest {
  schemaVersion: 2
  /** Of the application. */
  version: string
  buildId: BuildId
  sdkMode: SdkMode
  sourceCommit: string
  node: string
  engine: string
  /** Every file of the packaged engine but this one, by path. */
  files: { path: string; bytes: number; sha256: string }[]
}

interface Crate {
  name: string
  version: string
  source?: string
  checksum?: string
}

export interface SbomInput {
  name: string
  version: string
  channel: string
  /** Of the commit the candidate was built from. */
  timestamp: string
  cargoLock: string
  runtime: RuntimeManifest
}

const digest = (bytes: string | Buffer) => createHash("sha256").update(bytes).digest("hex")
const byText = (a: string, b: string) => (a < b ? -1 : a > b ? 1 : 0)

function crateComponent(crate: Crate) {
  const git = crate.source?.startsWith("git+") ? crate.source.slice("git+".length) : undefined
  // The part behind `#` is the commit; the query names what was asked for.
  const purl = `pkg:cargo/${crate.name}@${crate.version}` + (git ? `?vcs_url=${encodeURIComponent(`git+${git.replace(/\?[^#]*/, "").replace("#", "@")}`)}` : "")
  return {
    type: "library",
    "bom-ref": purl,
    name: crate.name,
    version: crate.version,
    purl,
    ...(crate.checksum ? { hashes: [{ alg: "SHA-256", content: crate.checksum }] } : {}),
  }
}

export function buildSbom(input: SbomInput): string {
  const lock = Bun.TOML.parse(input.cargoLock) as { package?: Crate[] }
  const { runtime } = input
  const node = runtime.files.find((file) => /^node\/(bin\/node|node\.exe)$/.test(file.path))
  const components = [
    ...(lock.package ?? []).map(crateComponent),
    { type: "application", "bom-ref": "engine:opencode", name: "opencode", version: runtime.engine },
    {
      type: "application",
      "bom-ref": "engine:node",
      name: "node",
      version: runtime.node,
      purl: `pkg:generic/node@${runtime.node}`,
      ...(node ? { hashes: [{ alg: "SHA-256", content: node.sha256 }] } : {}),
    },
    ...runtime.files.map((file) => ({
      type: "file",
      "bom-ref": `file:runtimes/engine/${file.path}`,
      name: `runtimes/engine/${file.path}`,
      hashes: [{ alg: "SHA-256", content: file.sha256 }],
    })),
  ].sort((a, b) => byText(a["bom-ref"], b["bom-ref"]))
  const { name, version, channel } = input
  const body = {
    metadata: {
      timestamp: input.timestamp,
      component: { type: "application", "bom-ref": "candidate", name, version },
      properties: [
        { name: "alpha:release:channel", value: channel },
        { name: "codepuppy:release:source-commit", value: runtime.sourceCommit },
        { name: "codepuppy:cargo-lock:sha256", value: digest(input.cargoLock) },
      ],
    },
    components,
  }
  // A version 5 identifier in form; its bits are the digest of what the bill says.
  const id = digest(JSON.stringify(body))
  const serial = [id.slice(0, 8), id.slice(8, 12), `5${id.slice(13, 16)}`, `8${id.slice(17, 20)}`, id.slice(20, 32)].join("-")
  return `${JSON.stringify({ bomFormat: "CycloneDX", specVersion: "1.6", serialNumber: `urn:uuid:${serial}`, version: 1, ...body }, null, 2)}\n`
}

/** The crates whose address holds an account, or leads to a disk. It would stand in the bill, so it is not repeated here. */
function privateSources(cargoLock: string) {
  const { package: crates = [] } = Bun.TOML.parse(cargoLock) as { package?: Crate[] }
  return crates.filter(({ source }) => {
    if (!source) return false
    const { protocol, username, password } = new URL(source.replace(/^[a-z]+\+/, ""))
    return protocol === "file:" || username !== "" || password !== ""
  }).map((crate) => `${crate.name} comes from an address that is for the builder only`)
}

/** Why `text` is not the bill of these inputs; it is only when a new one would read the same. */
export function checkSbom(text: string, input: SbomInput): string[] {
  let bill: { bomFormat?: string; specVersion?: string; serialNumber?: string; components?: { "bom-ref"?: string }[] }
  try {
    bill = JSON.parse(text)
  } catch {
    return ["the SBOM is not JSON"]
  }
  const problems = privateSources(input.cargoLock)
  if (bill.bomFormat !== "CycloneDX" || bill.specVersion !== "1.6") problems.push(`the SBOM is ${bill.bomFormat} ${bill.specVersion}, not CycloneDX 1.6`)
  if (!/^urn:uuid:[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(bill.serialNumber ?? "")) problems.push("the SBOM has no serial number")
  const references = (bill.components ?? []).map((component) => component["bom-ref"] ?? "")
  if (new Set(references).size !== references.length || references.includes("")) problems.push("the SBOM names a component twice or not at all")
  const expected = buildSbom(input)
  const known = new Set(references)
  const missing = (JSON.parse(expected).components as { "bom-ref": string }[]).filter((component) => !known.has(component["bom-ref"]))
  if (missing.length > 0) problems.push(`the SBOM lacks ${missing.length} components, first ${missing[0]!["bom-ref"]}`)
  else if (text !== expected) problems.push("the SBOM is not the one its inputs give")
  return problems
}
