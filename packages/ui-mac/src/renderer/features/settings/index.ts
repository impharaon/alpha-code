// features/settings 的唯一公开入口(ADR-056 决定 3)。
export { SettingsPage } from "./settings-page"
export { SettingsSidebar } from "./settings-sidebar"
export { createSettingsStore, settingsStore, failureText, SAVED_HINT_MS, type SettingsStore, type SettingsStoreApi, type SettingsChange, type RowState } from "./settings-store"
export { SETTINGS_GROUPS, SETTINGS_SECTIONS, settingsSection, registerSettingsSlot, settingsSlot, type SettingsSectionId, type SettingsSlotId, type SettingsSlotContext } from "./sections"
export { SHORTCUTS, effectiveKeybind, keybindToCombo, comboToKeybind, type ShortcutDefinition } from "./keybinds"
export { resetShortcuts, type ThemeControl } from "./sections-personal"
export type { SystemApis } from "./sections-system"
