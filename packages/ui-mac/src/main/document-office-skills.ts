// #1895 单元三(设计 §6 D1–D2):办公技能树不再随应用资源分发,只在预装的 `package:office` 里。文档环境交给模型的
// `skills` 就是这个已安装、已启用的全局包里 `office-docs` 技能的目录;包没装、被停用或缺这个技能时具名失败,
// 不回落到任何别的路径。
import { realpathSync } from "node:fs"
import { join } from "node:path"
import { installedPackages } from "./packages-store/queries"

export const OFFICE_PACKAGE_ID = "package:office"
export const OFFICE_DOCS_SKILL = "office-docs"

export type OfficeSkillsUnavailableReason = "not-installed" | "disabled" | "skill-missing"

const REASON_TEXT: Record<OfficeSkillsUnavailableReason, string> = {
  "not-installed": "is not installed",
  disabled: "is turned off",
  "skill-missing": "has no office-docs skill",
}

export class OfficeSkillsUnavailableError extends Error {
  readonly code = "office-skills-unavailable"
  constructor(readonly reason: OfficeSkillsUnavailableReason) {
    super(`document environment unavailable: the Office documents plugin ${REASON_TEXT[reason]}; install or turn it on in the Customization Center`)
    this.name = "OfficeSkillsUnavailableError"
  }
}

/** The installed `office-docs` skill directory of the global, enabled `package:office`. */
export function officeDocsSkillsDirectory(userData: string): string {
  const office = installedPackages(userData).find((item) => item.scope === "global" && item.manifest.id === OFFICE_PACKAGE_ID)
  if (!office) throw new OfficeSkillsUnavailableError("not-installed")
  const skill = office.entries.find(({ entry }) => entry.kind === "skill" && entry.sourceName === OFFICE_DOCS_SKILL)
  if (!skill || skill.entry.kind !== "skill") throw new OfficeSkillsUnavailableError("skill-missing")
  if (!office.enabled || !skill.enabled) throw new OfficeSkillsUnavailableError("disabled")
  return realpathSync(join(office.root, skill.entry.directory))
}
