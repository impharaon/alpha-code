// What the start of a connector says on the pipe, held to the samples the native host is held to as well
// (codepuppy-desktop/crates/codepuppy-engine/src/sidecar_wire/tests/connectors.rs).
import { afterEach, expect, test } from "bun:test"
import { CODEPUPPY_BOOTSTRAP_VERSION, parseCodePuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
import {
  createPinnedFileRequester,
  isAppEndpoints,
  isCuaHostGrant,
  isManagedFirstPartyBinding,
  isRuntimeDependencyFacts,
  parseConnectorLaunchMainMessage,
  parseConnectorLaunchSidecarMessage,
  type ManagedFirstPartyBinding,
} from "@opencode/util/codepuppy-connector-launch"
import wire from "../../../codepuppy-desktop/crates/codepuppy-engine/testdata/connector-launch.json"
import { testBootstrap, unpublishTestBootstrap } from "../test-fixtures/codepuppy-bootstrap"

afterEach(unpublishTestBootstrap)

test("the engine says each of its messages as the samples have them", () => {
  const { "ensure-file": file, "ensure-entry": entry, "cancel-file": cancelled, ...launches } = wire.toHost
  for (const message of Object.values(launches)) expect(parseConnectorLaunchSidecarMessage(message) as unknown).toEqual(message)
  const said: unknown[] = []
  const requester = createPinnedFileRequester((message) => said.push(message), "1")
  const abort = new AbortController()
  // The requester counts from 1, and the sample of the first file is number 7.
  for (let id = 1; id < file.id; id++) void requester.ensureFile("speech-model/any/other", AbortSignal.any([]), () => {})
  void requester.ensureFile("speech-model/any/silero-vad", abort.signal, () => {})
  expect(isManagedFirstPartyBinding(entry.entryFor)).toBeTrue()
  void requester.ensureEntry("speech-model/any/silero-vad", entry.entryFor as ManagedFirstPartyBinding, AbortSignal.any([]), () => {})
  abort.abort()
  expect(said.slice(-3)).toEqual([file, entry, cancelled])
})

test("the engine takes each answer of the host", async () => {
  const { "file-progress": progress, file, "file-failed": failed, "entry-download": download, "entry-failed": broken, ...launches } = wire.toEngine
  // Where the channel of a container is, the pipe says beside the answer, and its bridge hands it over as a port.
  const { stream, ...container } = launches.container
  expect(stream.channelId).toBeGreaterThan(0)
  for (const message of Object.values({ ...launches, container })) expect(parseConnectorLaunchMainMessage(message) as unknown).toEqual(message)
  expect(isRuntimeDependencyFacts(launches.dependencies.value)).toBeTrue()
  expect(isAppEndpoints(launches.endpoints.value)).toBeTrue()
  expect(isCuaHostGrant(launches["computer-host"].value)).toBeTrue()
  expect(launches.assets.value).toEqual(wire.launchers)

  for (const answer of [file, failed]) {
    const heard: unknown[] = []
    const requester = createPinnedFileRequester(() => {}, "1")
    for (let id = 1; id < answer.id; id++) void requester.ensureFile("speech-model/any/other", AbortSignal.any([]), () => {})
    const asked = requester.ensureFile("speech-model/any/silero-vad", AbortSignal.any([]), (received, total) => heard.push([received, total]))
    const entry = requester.ensureEntry("speech-model/any/silero-vad", wire.toHost["ensure-entry"].entryFor as ManagedFirstPartyBinding, AbortSignal.any([]), (update) => heard.push(update))
    for (const message of [progress, download, broken, answer]) expect(requester.receive(message)).toBeTrue()
    expect(heard).toEqual([[progress.received, progress.total], download.preparation, broken.preparation])
    expect(await asked as unknown).toEqual(answer.delivery)
    requester.close()
    expect(await entry).toEqual({ result: { ok: false, error: "cancelled" } })
  }
})

test("the engine starts with the launchers and the document runtime of the samples", () => {
  const { launchers, documents } = wire
  const document = parseCodePuppyBootstrap({ ...testBootstrap({ userData: "/u/U", globalRoot: "/u/.codepuppy" }), v: CODEPUPPY_BOOTSTRAP_VERSION, sidecarGeneration: 1, launchers, documents })
  expect(document.launchers as unknown).toEqual(launchers)
  expect(document.documents as unknown).toEqual(documents)
})
