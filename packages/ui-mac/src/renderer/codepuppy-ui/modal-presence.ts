// 强模态在场信号的唯一实现在设计系统(`design-system/modal-presence.ts`,#2000 UX-08 起设计系统的弹窗自己上报);
// 这里转口,旧调用方(dialog-core、命令面板、右栏菜单、预览协调器)照旧从这里导入。
export { enterModal, modalPresent, subscribeModalPresence } from "../design-system/modal-presence"
