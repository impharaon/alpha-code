import electron from "electron"
import { createLayerStore } from "./layer-store"
import { SETTINGS_STORE } from "./store-keys"
export function getStore(name = SETTINGS_STORE) {
  return createLayerStore(electron.app.getPath("userData"), name)
}
