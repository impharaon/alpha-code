import { expect, test } from "bun:test"
import raw from "../../../ext/host/shared/cn-mirrors.v1.json"
import { CN_MIRROR_ENV, loadCnMirrors } from "./cn-mirrors"

test("one bundled mirror map permits exactly three HTTPS environment keys", () => {
  expect(Object.isFrozen(CN_MIRROR_ENV)).toBe(true)
  for (const environment of [{ ...raw.environment, NODE_OPTIONS: "--import=bad" }, { ...raw.environment, UV_DEFAULT_INDEX: "http://mirror.test" }, { ...raw.environment, PIP_INDEX_URL: "https://user:pass@mirror.test" }]) expect(() => loadCnMirrors({ ...raw, environment })).toThrow("[cn-mirrors]")
})
