// features/extensions 的唯一公开入口(ADR-056 决定 3)。
// 投影排在前面:定制中心(extensions/)也从这里读它,先导出纯函数,装载顺序上不依赖两个组件。
export { catalogPackageSections, findManagedPackage, installedEntries, packageLabel, packageOwnerKey, packageOwners, packageScopeOf, packageSections, sectionOfType, type InstalledEntry } from "./installed"
export { ExtensionsSidebar } from "./extensions-sidebar"
export { ExtensionsPage } from "./extensions-page"
