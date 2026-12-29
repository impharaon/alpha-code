// What the document tools say on the pipe, held to the samples the native host is held to as well
// (codepuppy-desktop/crates/codepuppy-engine/src/sidecar_wire/tests/documents.rs).
import { expect, test } from "bun:test"
import {
  isDeferredDocumentCheck,
  isDocumentCheckAdmission,
  isDocumentEnvironment,
  isDocumentPythonEnvironment,
  isDocumentUserFile,
  isRenderResult,
  parseDocumentHostReply,
  parseDocumentHostRequest,
} from "../../util/src/codepuppy-document"
import { parseDocumentRuntimeMessage } from "../host/main/codepuppy-sidecar-messages"
import wire from "../../../codepuppy-desktop/crates/codepuppy-engine/testdata/documents.json"

test("the engine says each of its messages as the samples have them", () => {
  const { cancel, tried, "try-failed": failed, "try-cancelled": cancelled, admitted, "chat-gone": gone, ...requests } = wire.toHost
  for (const request of Object.values(requests)) expect(parseDocumentHostRequest(request) as unknown).toEqual(request)
  for (const receipt of [tried, failed, cancelled]) expect(parseDocumentRuntimeMessage(receipt) as unknown).toEqual(receipt)
  for (const said of [admitted, gone]) expect(isDocumentCheckAdmission(said.admission)).toBeTrue()
  // `documentCall` of hub-bridge.ts posts it under the id of the request.
  expect(cancel).toEqual({ type: "codepuppy.document.host.cancel", id: requests.environment.id, sidecarGeneration: 1 })
})

test("the engine takes each answer and each notice of the host", () => {
  const { "check-ready": ready, extracting, ready: there, failed, verify, "verify-cancel": cancel, ...answers } = wire.toEngine
  for (const answer of Object.values(answers)) expect(parseDocumentHostReply(answer) as unknown).toEqual(answer)
  for (const notice of [extracting, there, failed, verify, cancel]) expect(parseDocumentRuntimeMessage(notice) as unknown).toEqual(notice)
  expect(isDocumentPythonEnvironment(answers["python-environment"].value)).toBeTrue()
  expect(isDocumentEnvironment(answers.environment.value)).toBeTrue()
  expect(answers["user-files"].value.every(isDocumentUserFile)).toBeTrue()
  for (const result of [answers.rendered, answers["not-rendered"], answers["changed-meanwhile"]]) expect(isRenderResult(result.value)).toBeTrue()
  expect(isDeferredDocumentCheck(ready.check)).toBeTrue()
})
