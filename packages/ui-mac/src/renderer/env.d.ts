// `window.api` 的唯一声明:alpha 自己的完整面(renderer 的全部使用点)。冻结前端包退役后 program 里不再有第二份声明。
import type { ElectronAPI } from "../preload/types"

declare global {
  interface Window {
    api: ElectronAPI
  }
}
