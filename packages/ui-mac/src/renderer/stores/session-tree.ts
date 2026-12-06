// 会话树的共用常量(DESIGN-v033-plugins-preview-office §4.1、§6):沿 parentID 上溯或往下读子会话的深度上限。
// 放在 stores/ 一侧,目录 store 的子树读取与过渡目录里的产物范围判定都从这里取,不让 stores/ 反向引用 codepuppy-ui/。
/** 沿 parentID 上溯 / 往下读子会话的深度上限(方案 §2.5)。 */
export const SCOPE_ANCESTRY_MAX_DEPTH = 16
