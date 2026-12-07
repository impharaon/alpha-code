// factory-deny — REQ-067(用户拍板 2026-07-08,与 REQ-065 修订同一口径):上游默认禁项**零明文**。
//
// customize-opencode 这类「上游自带、alpha 出厂即禁」的技能,禁用是产品内置行为,不该以
// `permission.skill.<n>: "deny"` 明文出现在用户配置(`<current-environment-root>/codepuppy.jsonc`)里 —— 用户配置只放
// 用户自己的东西。名单是常量(#1522 customize-opencode 永久禁用),`#1698`(design §10 R7)起就住在这里、main import 它,
// 不再经任何通道(此前经 `CODEPUPPY_FACTORY_DENY_SKILLS` 过河,通道缺席或写坏时名单变空 —— 失效即放开,已删)。本模块
// 内存注入:`permission.skill.<n> = "deny"`(弃用技能覆盖用户配置,其余 set-if-absent)。
// 斜杠菜单的隐藏由 renderer 读 gov-read 的 factoryDenied 完成(REQ-066 过滤同源)。
//
// #1994(DESIGN-desktop-sole-authority-and-ux §4.1.2):同名占位 command(指路 /customize-codepuppy)已退役 —— 它本身就是
// 一条以上游名字出现在斜杠菜单与模型上下文里的命令;禁用只由 skill.transform 拿掉 + permission.hook.evaluate deny 执行。

/** 上游自带、Code Puppy 出厂即禁的技能(#1522:customize-opencode 永久禁用)。main(codepuppy-builtin-policy.ts、engine-config-truth-boot.ts、ext-ipc.ts 经 factoryDeniedSkills)用同一份。 */
export const FACTORY_DENIED_SKILLS = ["customize-opencode"] as const

export function applyFactoryDeny(cfg: Record<string, unknown>): string[] {
  const permission =
    cfg.permission && typeof cfg.permission === "object" && !Array.isArray(cfg.permission)
      ? (cfg.permission as Record<string, unknown>)
      : ((cfg.permission = {}) as Record<string, unknown>)
  const skill =
    permission.skill && typeof permission.skill === "object" && !Array.isArray(permission.skill)
      ? (permission.skill as Record<string, unknown>)
      : ((permission.skill = {}) as Record<string, unknown>)

  const applied: string[] = []
  for (const n of FACTORY_DENIED_SKILLS) {
    // #1522:删后追加,确保旧同名 allow 或后置通配 allow 都不能覆盖永久 deny。
    if (n === "customize-opencode") delete skill[n]
    if (!(n in skill)) {
      skill[n] = "deny"
      applied.push(n)
    }
  }
  return applied
}

/** 出厂禁用的技能名(常量,不依赖任何环境)。`#1665`:2.x 下禁用由 skill.transform 拿掉 + permission.hook.evaluate 一律 deny 执行
 *  (不再写 `permission.skill`,2.x 没有整份配置的钩子)。 */
export function factoryDeniedSkills(): string[] {
  return [...FACTORY_DENIED_SKILLS]
}
