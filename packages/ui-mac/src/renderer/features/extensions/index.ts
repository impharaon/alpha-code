// features/extensions 的唯一公开入口(ADR-056 决定 3)。
// 投影排在前面:定制中心(extensions/)也从这里读它,先导出纯函数,装载顺序上不依赖两个组件。
export { catalogPackageSections, findManagedPackage, installedEntries, isInternalAgent, isMultiComponentPackage, packageEntityCards, packageLabel, packageOwnerKey, packageOwners, packageScopeOf, packageSections, provenanceLabel, recommendedOnPage, sectionOfType, type EntityProvenance, type InstalledEntry, type PackageEntityCard } from "./installed"
export { ExtensionsSidebar } from "./extensions-sidebar"
export { ExtensionsPage } from "./extensions-page"
