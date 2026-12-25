/** The two shipped desktop targets (DESIGN desktop-build-and-delivery-tiers §4.1). Pure type leaf shared by build declarations and runtime resource resolution. */
export type DesktopTarget = { platform: "darwin"; arch: "arm64" } | { platform: "win32"; arch: "x64" }
