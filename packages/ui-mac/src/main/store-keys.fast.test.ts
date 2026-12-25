import { describe, expect, test } from "bun:test"
import {
  GENERIC_SETTINGS_ACCESS_ERROR,
  GENERIC_STORE_NAME_ERROR,
  RENDERER_SETTINGS_KEY,
  GENERIC_STORE_RESERVED_ERROR,
  GENERIC_STORE_UNKNOWN_ERROR,
  RENDERER_SETTINGS_STORE,
  assertGenericStoreAccess,
  assertGenericStoreName,
} from "./store-keys"
import { USER_DATA_LAYOUT } from "../../../ext/host/main/user-data-layout"

describe("generic renderer store Settings ratchet", () => {
  test("rejects get/set/delete access to the typed Settings authority target", () => {
    expect(() => assertGenericStoreAccess(RENDERER_SETTINGS_STORE, RENDERER_SETTINGS_KEY)).toThrow(
      GENERIC_SETTINGS_ACCESS_ERROR,
    )
  })

  test("rejects clearing the Settings authority store", () => {
    expect(() => assertGenericStoreAccess(RENDERER_SETTINGS_STORE)).toThrow(GENERIC_SETTINGS_ACCESS_ERROR)
  })

  test("rejects case-folded and Windows trailing aliases across get, set, delete and clear", () => {
    for (const name of ["DEFAULT.DAT", "default.dat.", "default.dat ", "DeFaUlT.DaT. "]) {
      expect(() => assertGenericStoreAccess(name, RENDERER_SETTINGS_KEY)).toThrow(GENERIC_SETTINGS_ACCESS_ERROR)
      expect(() => assertGenericStoreAccess(name)).toThrow(GENERIC_SETTINGS_ACCESS_ERROR)
    }
  })

  test("rejects path separator store aliases before a store can be opened", () => {
    for (const name of ["default.dat/settings.v3", "default.dat\\settings.v3"]) {
      expect(() => assertGenericStoreAccess(name, RENDERER_SETTINGS_KEY)).toThrow(GENERIC_STORE_NAME_ERROR)
      expect(() => assertGenericStoreAccess(name)).toThrow(GENERIC_STORE_NAME_ERROR)
    }
  })

  test("rejects NTFS ADS aliases across get, set, delete and clear", () => {
    for (const [name, key] of [
      ["default.dat:stream", RENDERER_SETTINGS_KEY],
      [RENDERER_SETTINGS_STORE, "settings.v3:$DATA"],
      ["default.dat::$DATA", RENDERER_SETTINGS_KEY],
      ["DeFaUlT.DaT:StReAm", "SeTtInGs.V3:$dAtA"],
    ]) {
      expect(() => assertGenericStoreAccess(name, key)).toThrow(GENERIC_SETTINGS_ACCESS_ERROR)
      expect(() => assertGenericStoreAccess(name)).toThrow(GENERIC_SETTINGS_ACCESS_ERROR)
    }
  })

  test("keeps unrelated stores and keys available", () => {
    expect(assertGenericStoreAccess(RENDERER_SETTINGS_STORE, "tabs.v1")).toBeUndefined()
    expect(assertGenericStoreAccess(RENDERER_SETTINGS_STORE, "tabs.v1:scope")).toBeUndefined()
    expect(assertGenericStoreAccess("opencode.global.dat", RENDERER_SETTINGS_KEY)).toBeUndefined()
    // #1857: only the renderer's own canonical store names open; a trailing NTFS alias of one is not one of them
    expect(() => assertGenericStoreAccess("opencode.global.dat. ", RENDERER_SETTINGS_KEY)).toThrow(GENERIC_STORE_UNKNOWN_ERROR)
  })
})

describe("generic renderer store names (#1857)", () => {
  test("the renderer's own stores open, including the dynamic workspace / draft / window ones", () => {
    for (const name of ["default.dat", "opencode.global.dat", "opencode.workspace.abc.0123abcd.dat", "opencode.draft.d-1.42.dat", "opencode.window.main-1.dat"])
      expect(assertGenericStoreName(name)).toBeUndefined()
  })

  test("every main-owned user data file is refused by name", () => {
    for (const name of Object.values(USER_DATA_LAYOUT)) {
      expect(() => assertGenericStoreName(name)).toThrow(name.includes("/") ? GENERIC_STORE_NAME_ERROR : GENERIC_STORE_RESERVED_ERROR)
      expect(() => assertGenericStoreName(name.toUpperCase() + ".")).toThrow(name.includes("/") ? GENERIC_STORE_NAME_ERROR : GENERIC_STORE_RESERVED_ERROR)
    }
  })

  test("main stores and anything that is not a renderer store are refused", () => {
    for (const name of ["opencode.settings", "opencode.updater", "catalog-channel-state.json", "installs.json", "opencode..dat", "x.dat", "opencode.global.dat:stream", "DEFAULT.DAT"])
      expect(() => assertGenericStoreName(name)).toThrow(GENERIC_STORE_UNKNOWN_ERROR)
  })
})
