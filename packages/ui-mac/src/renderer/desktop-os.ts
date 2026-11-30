/** The renderer's existing OS projection, shared by the platform provider and permission disclosure. */
export function desktopOS() {
  const ua = navigator.userAgent
  if (ua.includes("Mac")) return "macos" as const
  if (ua.includes("Windows")) return "windows" as const
  if (ua.includes("Linux")) return "linux" as const
  return undefined
}
