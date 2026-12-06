import type { CodePuppyProject, CodePuppySession } from "./use-projects"
import { projectLabel } from "./route"

// opencode represents all non-Git directories as one internal "/" project. The data layer keeps
// that project only as a live-update sentinel; the sidebar projects the sessions back to their real
// directories. A residual "/" session is deliberately omitted: "/" is never a user-facing project.
export function projectSidebarGroups(projects: CodePuppyProject[]): CodePuppyProject[] {
  const result: CodePuppyProject[] = []
  for (const project of projects) {
    if (project.worktree !== "/") {
      result.push(project)
      continue
    }
    const groups = new Map<string, CodePuppySession[]>()
    for (const session of project.sessions) {
      if (!session.directory || session.directory === "/") continue
      const list = groups.get(session.directory)
      if (list) list.push(session)
      else groups.set(session.directory, [session])
    }
    const entries = [...groups.entries()].sort((a, b) => (b[1][0]?.updated ?? 0) - (a[1][0]?.updated ?? 0))
    for (const [directory, sessions] of entries) {
      result.push({
        id: `global:${directory}`,
        worktree: directory,
        name: projectLabel(directory),
        color: undefined,
        directories: [directory],
        sessions,
        loaded: project.loaded,
      })
    }
  }
  return result
}

/**
 * #1927(DESIGN-v033-shell-layout-a11y §4.8):同名项目怎么在左栏里分得开。重名显示「名称 · 父目录名」,
 * 父目录也重名(或没有父目录)退到完整路径;可见项目与已归档共用这一条。
 */
export function disambiguateProjectNames(entries: ReadonlyArray<{ worktree: string; name: string }>): Array<{ worktree: string; name: string }> {
  const parentOf = (worktree: string) => worktree.replace(/[\/\\]+$/, "").split(/[\/\\]/).filter(Boolean).at(-2)
  return entries.map((entry) => {
    const twins = entries.filter((other) => other !== entry && other.name === entry.name)
    if (twins.length === 0) return { ...entry }
    const parent = parentOf(entry.worktree)
    const clash = !parent || twins.some((other) => parentOf(other.worktree) === parent)
    return { ...entry, name: clash ? entry.worktree : `${entry.name} · ${parent}` }
  })
}
