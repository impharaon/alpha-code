// The cross-language half of G3 over the real tree, the same with one defect at a time, and the golden vectors through
// the TypeScript end of each contract. The one place that runs it is
// `packages/ui-mac/src/main/native-architecture.fast.test.ts`; `codepuppy-desktop/tests/contracts/wire_golden/mod.rs` runs
// the same vectors through the desktop.
import { expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join, resolve } from "node:path"
import { parseUnattendedAck, type UnattendedLive } from "../../packages/ui-mac/src/main/codepuppy-sidecar-messages"
import { createUnattendedRuns } from "../../packages/ui-mac/src/main/codepuppy-unattended"
import { checkSelectedModel, preflightBlockReason, preferredModelRef } from "../../packages/ui-mac/src/renderer/codepuppy-ui/model-default-core"
import { createEngineClient } from "../../packages/ui-mac/src/renderer/services/engine-client"
import { readWorkspaceSources } from "./rules"
import {
  checkWire,
  collectWireViolations,
  type DocumentCase,
  documentOf,
  type FrameInput,
  readWireInputs,
  type Vectors,
  WIRE_MODULE,
  WIRE_RUST,
  WIRE_TARGET,
  type WireInputs,
} from "./wire"

const root = resolve(import.meta.dir, "../..")
const files = readWorkspaceSources(join(root, "codepuppy-desktop"))
const inputs = readWireInputs(root)
const { vectors } = inputs

// ── the vectors ───────────────────────────────────────────────────────────────────────────────

for (const of of vectors.documents) {
  test.each(of.cases.map(one => [one.case, one] as const))(`golden vectors: ${of.contract} (${of.tier}) with %s`, (_, one) => {
    expect(inputs.accepts(of.contract, documentOf(of, one))).toBe(one.accepted)
  })
}

const GENERATION = 2
function bytesOf(frame: FrameInput) {
  if ("raw" in frame) return Buffer.from(frame.raw, "hex")
  const payload = "text" in frame ? Buffer.from(frame.text, "utf8") : Buffer.from(frame.hex, "hex")
  const header = Buffer.alloc(5)
  header.writeUInt8(frame.kind, 0)
  header.writeUInt32BE(payload.length, 1)
  return Buffer.concat([header, payload])
}

/** What the engine's end of the pipe makes of `frames`: the real bridge in a real process, with an entry that says what reached it. */
function received(entry: string, frames: FrameInput[]) {
  const start: FrameInput = { kind: 1, text: JSON.stringify({ v: 1, generation: GENERATION, requestId: 1, kind: "start", type: "start" }) }
  const bridge = readFileSync(join(root, "codepuppy-desktop/crates/codepuppy-engine/assets/pipe-parent-port.mjs"), "utf8")
  const run = spawnSync("node", ["--eval", bridge, "--", entry], { input: Buffer.concat([start, ...frames].map(one => (Buffer.isBuffer(one) ? one : bytesOf(one)))), timeout: 10_000 })
  const sent: Array<{ kind: number; payload: Buffer }> = []
  for (let at = 0; at < run.stdout.length; ) {
    const end = at + 5 + run.stdout.readUInt32BE(at + 1)
    sent.push({ kind: run.stdout[at]!, payload: run.stdout.subarray(at + 5, end) })
    at = end
  }
  const fatal = sent.filter(frame => frame.kind === 1).map(frame => JSON.parse(frame.payload.toString("utf8")))
  if (run.status !== 0) {
    expect(fatal).toMatchObject([{ kind: "fatal-startup-error", code: "pipe-protocol" }])
    return "refused"
  }
  expect(fatal).toEqual([])
  const reached = run.stderr.toString("utf8").split("\n").filter(Boolean).map(line => JSON.parse(line))
  expect(reached.filter(message => message.type === "start" || message.type === "stop")).toHaveLength(2)
  if (reached.some(message => message.note === "frame")) return "delivered"
  const onChannel = (kind: number) => sent.filter(frame => frame.kind === kind && frame.payload.readUInt32BE(4) === 1)
  // A duplicate ends the stream as a protocol error; the first one was granted its credit.
  if (onChannel(5).some(frame => frame.payload[8] === 3)) return "closed"
  return onChannel(4).length ? "opened" : "nothing"
}

test("golden vectors: the engine end of the pipe takes, ignores and refuses the same frames as the desktop", () => {
  const scratch = mkdtempSync(join(tmpdir(), "wire-golden-"))
  try {
    const entry = join(scratch, "entry.mjs")
    writeFileSync(entry, 'process.parentPort.on("message", ({ data }) => console.error(JSON.stringify(data)))\n')
    for (const one of vectors.frames) {
      // A frame that is not whole and one of another generation look the same from here: nothing happens.
      const expected = one.outcome === "ignored" || one.outcome === "incomplete" ? "nothing" : one.outcome
      expect(received(entry, one.frames), one.case).toBe(expected)
    }
  } finally {
    rmSync(scratch, { recursive: true, force: true })
  }
})

test("golden vectors: an acknowledgement counts once and only for the list it names", async () => {
  for (const one of vectors.revisions) {
    const runs = createUnattendedRuns()
    const lists: UnattendedLive[] = []
    const ready: number[] = []
    const detach = runs.attach(message => void lists.push(message))
    for (const step of one.steps) {
      if ("publish" in step) {
        const seq = lists.length + 1
        void runs.register(`ses_${seq}`, { promptID: `msg_${seq}` }).then(done => done && ready.push(seq))
        expect(lists.at(-1)!.seq).toBe(seq)
        continue
      }
      const before = ready.length
      const ack = parseUnattendedAck({ type: "codepuppy.unattended.ack", seq: step.ack.seq, nonce: lists[step.ack.nonceOf - 1]!.nonce })
      expect(ack, one.case).toBeDefined()
      runs.acknowledge(ack!)
      await Bun.sleep(0)
      expect(ready.length - before, `${one.case}: ${JSON.stringify(step.ack)}`).toBe(step.taken ? 1 : 0)
    }
    detach("done")
  }
})

test("golden vectors: a selection of the user's own key is kept, and held back until the engine has it", () => {
  const model = (text: string) => preferredModelRef(text)!
  for (const one of vectors.byokRetention) {
    const engineModels = (one.engine ?? []).map(model)
    const facts = { loggedIn: false, platformProviderId: "alpha-cloud", engineModels }
    const verdict = checkSelectedModel(model(one.selected), {
      ...facts, accountUsable: false, configuredProviders: [], localKeyedByokProviders: one.localKeyed, catalog: null,
    })
    const send = preflightBlockReason(model(one.selected), { ...facts, engineFactsReady: one.engine !== null, hasConfiguredByok: one.localKeyed.length > 0 })
    expect({ selection: verdict.ok ? "kept" : verdict.reason, send: send ?? "allowed" }, one.case).toEqual({ selection: one.selection, send: one.send })
  }
})

test("golden vectors: a send whose answer never came is looked up by its id and never sent again", async () => {
  const id = "msg_golden"
  for (const one of vectors.ambiguousSend) {
    const calls: string[] = []
    const answer = (): Response => {
      if (one.answer === "transport") throw new TypeError("connection reset")
      if (one.answer === "timeout") throw new DOMException("no answer in time", "TimeoutError")
      if (one.answer === "server-error") return Response.json({ message: "upstream reset" }, { status: 502 })
      if (one.answer === "conflict") return Response.json({ _tag: "ConflictError", message: "taken" }, { status: 409 })
      if (one.answer === "session-not-found") return Response.json({ _tag: "SessionNotFoundError", message: "gone" }, { status: 404 })
      return Response.json({ data: { id, sessionID: "ses_1", type: "user", delivery: "queue" } })
    }
    const fetch = async (input: RequestInfo | URL, init?: RequestInit) => {
      const request = new Request(input, init)
      const call = `${request.method} ${new URL(request.url).pathname}`
      calls.push(call)
      if (call === "POST /api/session/ses_1/prompt") return answer()
      if (call === "GET /api/session/ses_1/inbox") {
        return Response.json({ data: one.found ? [{ id, sessionID: "ses_1", type: "user", delivery: "queue", time: { created: 1 }, data: { text: "hi" } }] : [] })
      }
      if (call === "GET /api/session/ses_1") return Response.json({ data: { id: "ses_1", projectID: "prj_1", title: "", location: { directory: "/work" }, time: { created: 1, updated: 1 } } })
      return Response.json({ message: "not here" }, { status: 404 })
    }
    const client = createEngineClient(
      { type: "sidecar", variant: "base", http: { url: "http://127.0.0.1:1" } },
      { fetch: fetch as typeof globalThis.fetch },
    )
    const admission = await client.session.promptAsync("ses_1", { messageID: id, delivery: "queue", parts: [{ type: "text", text: "hi" }] })
    const result = admission.admitted ? "admitted" : admission.failure.kind === "ambiguous" ? "unconfirmed" : "refused"
    expect({ probed: calls.some(call => call.endsWith("/inbox")), result }, one.case).toEqual({ probed: one.probed, result: one.result })
    expect(calls.filter(call => call.endsWith("/prompt")), one.case).toHaveLength(1)
  }
})

// ── the check ─────────────────────────────────────────────────────────────────────────────────

type Tree = { files: Map<string, string>; inputs: WireInputs }
const real = (): Tree => ({ files: new Map(files), inputs: { ...inputs, vectors: structuredClone(vectors), tiers: { ...inputs.tiers } } })

function rust(file: string, from: string | RegExp, to: string): Tree {
  const tree = real()
  const text = tree.files.get(file)!
  const edited = text.replace(from, to)
  expect(edited, `${file} has ${from}`).not.toBe(text)
  tree.files.set(file, edited)
  return tree
}
function contract(from: string, to: string): Tree {
  const tree = real()
  expect(inputs.source).toContain(from)
  tree.inputs.source = inputs.source.replace(from, to)
  return tree
}
function vector(change: (vectors: Vectors) => void): Tree {
  const tree = real()
  change(tree.inputs.vectors)
  expect(tree.inputs.vectors).not.toEqual(vectors)
  return tree
}
const documentCases = (of: Vectors, contract: string) => of.documents.find(one => one.contract === contract)!
const without = (contract: string, name: string) => vector(of => {
  const found = documentCases(of, contract)
  found.cases = found.cases.filter(one => one.case !== name)
})
const changed = (contract: string, name: string, change: Partial<DocumentCase>) => vector(of =>
  void Object.assign(documentCases(of, contract).cases.find(one => one.case === name)!, change))
const accepting = (contract: string, name: string): Tree => {
  const tree = real()
  const loose = documentOf(documentCases(vectors, contract), documentCases(vectors, contract).cases.find(one => one.case === name)!)
  tree.inputs.accepts = (of, value) => (of === contract && Bun.deepEquals(value, loose)) || inputs.accepts(of, value)
  return tree
}

test("G3: the Rust types, the vectors and the TypeScript decoders say the same", () => {
  expect(checkWire(files, inputs)).toEqual({ contracts: 4, documents: 40, behaviour: 34 })
})

const RULES = "CapabilityRulesDocument"
test.each<[string, () => Tree, string | RegExp]>([
  // The declaration and what was generated from it.
  ["the contract gains a member the desktop does not have", () => contract('effect: "allow"; match?: "exact" }', 'effect: "allow"; match?: "exact"; note: string }'), `G3 ${WIRE_RUST}: is not what ${RULES} in packages/ui-mac/src/shared/tool-policy-wire.ts says`],
  ["the contract loses a member", () => contract("& { at: string }", "& {}"), `G3 ${WIRE_RUST}: is not what ${RULES}`],
  ["the contract opens a closed value", () => contract('match?: "exact" }', "match?: string }"), `G3 ${WIRE_RUST}: is not what ${RULES}`],
  ["the contract gains a value nobody tried", () => contract('effect: "allow"; match', 'effect: "allow" | "deny"; match'), "a deny effect: the declared shape finds nothing wrong"],
  ["a member the check cannot read", () => contract("& { at: string }", "& { at: Date }"), "cannot read the type `Date`"],
  ["the Rust types take unknown members", () => rust(WIRE_RUST, "#[serde(deny_unknown_fields)]\npub struct CapabilityRuleEntry ", "pub struct CapabilityRuleEntry "), `G3 ${WIRE_RUST}: is not what`],
  ["the Rust types lose a required value", () => rust(WIRE_RUST, '    #[serde(rename = "allow")]\n    Allow,\n', ""), `G3 ${WIRE_RUST}: is not what`],
  ["the Rust types take null", () => rust(WIRE_RUST, 'deserialize_with = "present", ', ""), `G3 ${WIRE_RUST}: is not what`],
  ["the Rust types are gone", () => { const tree = real(); tree.files.delete(WIRE_RUST); return tree }, `G3 ${WIRE_RUST}: is not what`],
  // The tiers.
  ["a strict contract becomes an open read", () => {
    const tree = real()
    tree.inputs.tiers = { "strict-closed": inputs.tiers["strict-closed"].filter(name => name !== "ByokCatalogV2"), "postel-read": [...inputs.tiers["postel-read"], "ByokCatalogV2"] }
    return tree
  }, "G3 ByokCatalogV2: is no longer strict-closed"],
  ["the vectors call a strict contract an open read", () => vector(of => void (documentCases(of, "ByokCatalogV2").tier = "postel-read")), "ByokCatalogV2 is strict-closed, not postel-read"],
  ["a strict vector takes an unknown member", () => changed(RULES, "a member of an entry", { accepted: true }), "a member of an entry: strict-closed does not accept unknown-field"],
  ["a strict vector takes an unknown value", () => changed("ByokCatalogV2", "a later generation", { accepted: true }), "a later generation: strict-closed does not accept unknown-value"],
  ["an open read refuses an added member", () => changed("ModelCatalogV4", "a member of the catalog", { accepted: false }), "a member of the catalog: postel-read does not refuse unknown-field"],
  ["the TypeScript decoder takes an unknown member", () => accepting(RULES, "a member of an entry"), "a member of an entry: the TypeScript decoder accepts it"],
  ["the TypeScript decoder of a strict catalog takes an endpoint", () => accepting("ByokCatalogV2", "an endpoint of a provider"), "an endpoint of a provider: the TypeScript decoder accepts it"],
  // The vectors a defect would need to go unseen.
  ["no vector without a required member", () => without(RULES, "no effect"), `${RULES} has no vector for missing-field CapabilityRuleEntry.effect`],
  ["no vector with an unknown value", () => without(RULES, "a deny effect"), `${RULES} has no vector for unknown-value CapabilityRuleEntry.effect`],
  ["no vector with an unknown member", () => without(RULES, "a member next to the partitions"), `${RULES} has no vector for unknown-field CapabilityRulesDocument`],
  ["no vector with the member that may be left out", () => vector(of => {
    const document = documentCases(of, RULES).document as { partitions: Record<string, Record<string, Array<Record<string, unknown>>>> }
    delete document.partitions.anonymous!["user-global"]![0]!.match
  }), `${RULES} has no vector for CapabilityRuleEntry.match given`],
  ["no vector with a new classification", () => without("CloudJobStatusV1", "a kind of job nobody knew"), "CloudJobStatusV1 has no new-classification vector"],
  ["no vectors for a contract", () => vector(of => void (of.documents = of.documents.filter(one => one.contract !== "ModelCatalogV4"))), "has no vectors for ModelCatalogV4"],
  ["no vector with an oversized frame", () => vector(of => void (of.frames = of.frames.filter(one => one.case !== "oversized"))), "frames must say that oversized is refused, not nothing"],
  ["a duplicate acknowledgement counts", () => vector(of => {
    for (const step of of.revisions.find(one => one.case === "duplicate")!.steps) if ("ack" in step) step.taken = true
  }), "revisions must say that duplicate is taken,ignored, not taken,taken"],
  ["an old frame is delivered", () => vector(of => void (of.frames.find(one => one.case === "older-generation-message")!.outcome = "delivered")), "older-generation-message is ignored, not delivered"],
  ["the user's own selection is revoked", () => vector(of => void (of.byokRetention.find(one => one.case === "missing-from-the-engine-list")!.selection = "provider-gone")), "byokRetention must say that missing-from-the-engine-list is kept,byok-not-registered, not provider-gone,byok-not-registered"],
  ["an unregistered model may be sent", () => vector(of => void (of.byokRetention.find(one => one.case === "nothing-registered")!.send = "allowed")), "nothing-registered is kept,byok-not-registered, not kept,allowed"],
  ["an unanswered send is not looked up", () => vector(of => void (of.ambiguousSend.find(one => one.case === "timeout-not-found")!.probed = false)), "ambiguousSend must say that timeout-not-found is true,unconfirmed, not false,unconfirmed"],
  // The desktop's half.
  ["the Rust vector tests are not part of a target", () => rust(WIRE_TARGET.file, "mod wire_golden;\n", ""), "no Rust test of t00_baseline runs the documents vectors"],
  ["the Rust vector tests are built by some builds only", () => rust(WIRE_TARGET.file, "mod wire_golden;", "#[cfg(windows)]\nmod wire_golden;"), "no Rust test of t00_baseline runs the frames vectors"],
  ["a Rust vector test is skipped", () => rust(WIRE_MODULE.file, "#[test]\nfn an_unanswered_send", "#[test]\n#[ignore]\nfn an_unanswered_send"), "no Rust test of t00_baseline runs the ambiguousSend vectors"],
  ["the test target is not registered", () => rust("apps/desktop/Cargo.toml", 'name = "t00_baseline"', 'name = "t00_other"'), "the test target t00_baseline is not registered"],
])("G3: %s", (_, mutate, expected) => {
  const tree = mutate()
  const found = () => {
    const violations = collectWireViolations(tree.files, tree.inputs)
    if (violations.length) throw new Error(violations.join("\n"))
  }
  expect(found).toThrow(expected)
})
