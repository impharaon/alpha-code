// design §4.5 —— window 级设置协调器:串行重基,以及 authority-invalid 的显式修复入口。
import { describe, expect, test } from "bun:test"
import { createSettingsAuthorityCoordinator } from "./settings-authority-client"
import {
  CODEPUPPY_SETTINGS_DEFAULTS,
  type CodePuppySettings,
  type SettingsReadResult,
  type SettingsWriteResult,
} from "../../shared/settings-adapters"

/** 一份带 revision 的内存权威;`corrupt` 模拟磁盘上的设置读不出来(authority-invalid)。 */
function fakeAuthority(initial: { corrupt: boolean }) {
  let value: CodePuppySettings = structuredClone(CODEPUPPY_SETTINGS_DEFAULTS)
  let revision = 1
  let corrupt = initial.corrupt
  const writes: Array<{ value: CodePuppySettings; expectedRevision: string }> = []
  return {
    writes,
    api: {
      read: async (): Promise<SettingsReadResult> =>
        corrupt
          ? { ok: false, code: "authority-invalid", revision: `r${revision}` }
          : { ok: true, value: structuredClone(value), revision: `r${revision}` },
      validate: async () => ({ ok: true }) as const,
      write: async (input: { value: CodePuppySettings; expectedRevision: string }): Promise<SettingsWriteResult> => {
        writes.push(structuredClone(input))
        if (input.expectedRevision !== `r${revision}`) return { ok: false, code: "revision-conflict" }
        value = structuredClone(input.value)
        corrupt = false
        revision += 1
        return { ok: true, changed: true, value: structuredClone(value), revision: `r${revision}` }
      },
    },
  }
}

const withFontSize = (size: number) => (current: CodePuppySettings) => ({
  ...current,
  appearance: { ...current.appearance, fontSize: size },
})

describe("settings coordinator authority-invalid recovery (design §4.5)", () => {
  test("update refuses to overwrite a corrupt authority silently", async () => {
    const store = fakeAuthority({ corrupt: true })
    const { coordinator } = createSettingsAuthorityCoordinator(store.api)
    await expect(coordinator.update(withFontSize(20))).rejects.toThrow("authority-invalid")
    expect(store.writes).toEqual([])
  })

  test("repair rebases on the defaults with the corrupt authority's own revision and lands the change", async () => {
    const store = fakeAuthority({ corrupt: true })
    const { coordinator } = createSettingsAuthorityCoordinator(store.api)
    const seen: number[] = []
    coordinator.subscribe((snapshot) => seen.push(snapshot.value.appearance.fontSize))
    const repaired = await coordinator.repair(withFontSize(20))
    expect(store.writes).toEqual([
      { value: withFontSize(20)(CODEPUPPY_SETTINGS_DEFAULTS), expectedRevision: "r1" },
    ])
    expect(repaired).toEqual({ value: withFontSize(20)(CODEPUPPY_SETTINGS_DEFAULTS), revision: "r2" })
    expect(seen).toEqual([20])
    // 修复之后普通更新照常走协调器的已知权威。
    expect((await coordinator.update(withFontSize(22))).value.appearance.fontSize).toBe(22)
  })

  test("repair without a change writes the defaults as-is", async () => {
    const store = fakeAuthority({ corrupt: true })
    const { coordinator } = createSettingsAuthorityCoordinator(store.api)
    expect((await coordinator.repair()).value).toEqual(CODEPUPPY_SETTINGS_DEFAULTS)
  })

  test("on a healthy authority, repair is an ordinary update (no reset to defaults)", async () => {
    const store = fakeAuthority({ corrupt: false })
    const { coordinator } = createSettingsAuthorityCoordinator(store.api)
    await coordinator.update(withFontSize(18))
    const result = await coordinator.repair((current) => ({ ...current, keybinds: { ...current.keybinds, x: "mod+x" } }))
    expect(result.value.appearance.fontSize).toBe(18)
    expect(result.value.keybinds.x).toBe("mod+x")
  })
})
