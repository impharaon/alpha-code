/*
 * 样张外壳生成:按 data-mode / data-side 为每个画框生成顶栏、窄轨与二级上下文左栏,
 * 让各画框只写主区内容。放在 body 末尾同步执行,早于 ui.js 的图标与图表渲染。
 */
(function () {
  "use strict";
  const ic = (n, c) => `<i data-i="${n}"${c ? ` class="${c}"` : ""}></i>`;
  const br = (n, c) => `<i data-b="${n}"${c ? ` class="${c}"` : ""}></i>`;
  const kbd = (...k) => `<span class="ui-kbds">${k.map((x) => `<span class="ui-kbd">${x}</span>`).join("")}</span>`;
  const on = (cur, name) => (cur === name ? " is-on" : "");
  // 四个模式的上下文左栏顶部都保留可见的搜索入口(打开 ⌘K)
  const SEARCH = `<div class="cs-search">${ic("search", "s14")}搜索…${kbd("⌘", "K")}</div>`;

  function chatSide(a) {
    const s = (name, meta, extra = "") => `<div class="cs-item sub${on(a, name)}"><span class="lbl">${name}</span>${meta}${extra}</div>`;
    return `<aside class="cs">
      <div class="cs-h"><img class="mark" src="../../../packages/ui-mac/src/renderer/brand/brand-mark.png" alt="" /><b>Code Puppy</b><span class="grow"></span><button class="ui-iconbtn" aria-label="新对话">${ic("pencil")}</button></div>
      ${SEARCH}
      <div class="cs-body">
        <div class="cs-sec"><span class="grow">项目</span><button class="ui-iconbtn sm" aria-label="添加项目">${ic("plus", "s14")}</button></div>
        <div class="cs-item">${ic("folder-open", "s14")}<span class="lbl">codepuppy</span></div>
        ${s("季度经营分析报告", ic("loader", "s14 spin faint"))}
        ${s("分析 Q3 留存下降", `<span class="meta">12 分钟</span>`)}
        ${s("修复登录回调超时", `<span class="meta">2 小时</span>`)}
        ${s("整理发布说明", `<span class="meta">昨天</span>`)}
        <div class="cs-item sub faint" style="font-size:12px">显示另外 14 个</div>
        <div class="cs-item">${ic("folder", "s14")}<span class="lbl">alpha-platform</span></div>
        <div class="cs-item">${ic("folder", "s14")}<span class="lbl">品牌设计稿</span></div>
        <div class="cs-sec"><span class="grow">对话</span></div>
        <div class="cs-item${on(a, "周末旅行计划")}">${ic("message", "s14")}<span class="lbl">周末旅行计划</span><span class="meta">3 天</span></div>
        <div class="cs-item">${ic("message", "s14")}<span class="lbl">解释 Rust 生命周期</span><span class="meta">11-28</span></div>
      </div>
    </aside>`;
  }

  function hubSide(a) {
    const inst = (b, name, st, isIcon) => `<div class="cs-item${on(a, name)}">${isIcon ? ic(b, "s14") : br(b, "s16")}<span class="lbl">${name}</span><span class="ui-status ${st} only"><i class="d"></i></span></div>`;
    return `<aside class="cs">
      <div class="cs-h"><b>定制</b></div>
      ${SEARCH}
      <div class="cs-body">
        <div class="cs-item${on(a, "连接器")}">${ic("plug", "s14")}<span class="lbl">连接器</span></div>
        <div class="cs-item${on(a, "技能")}">${ic("book", "s14")}<span class="lbl">技能</span></div>
        <div class="cs-item${on(a, "助手")}">${ic("bot", "s14")}<span class="lbl">助手</span></div>
        <div class="cs-item${on(a, "扩展包")}">${ic("package", "s14")}<span class="lbl">扩展包</span></div>
        <div class="cs-sec"><span class="grow">已安装</span><span class="num" style="padding-right:8px">8</span></div>
        ${inst("github", "GitHub", "success")}
        ${inst("excel", "Excel", "success")}
        ${inst("word", "Word", "success")}
        ${inst("pdf", "PDF", "success")}
        ${inst("sqlite", "SQLite", "success")}
        ${inst("figma", "Figma", "warning")}
        ${inst("git-pr", "代码审查", "success", true)}
        ${inst("book", "每日总结", "success", true)}
      </div>
    </aside>`;
  }

  function autoSide(a) {
    const t = (name, st, when, cloud) => `<div class="cs-item two${on(a, name)}"><span class="ui-status ${st} only"><i class="d"></i></span><span class="stack"><span class="ellipsis">${name}</span><small>${when}</small></span>${cloud ? ic("cloud", "s14 faint") : ""}</div>`;
    return `<aside class="cs">
      <div class="cs-h"><b>自动化</b><span class="grow"></span><button class="ui-iconbtn" aria-label="新建自动化">${ic("plus")}</button></div>
      ${SEARCH}
      <div class="cs-filter"><div class="ui-seg sm" role="radiogroup"><button class="ui-seg-item" aria-checked="true">全部 <span class="cnt num">5</span></button><button class="ui-seg-item" aria-checked="false">本机 <span class="cnt num">4</span></button><button class="ui-seg-item" aria-checked="false">云端 <span class="cnt num">1</span></button></div></div>
      <div class="cs-body">
        ${t("每日站会摘要", "success", "明天 09:00")}
        ${t("依赖安全巡检", "running", "运行中 · 02:14")}
        ${t("竞品周报", "success", "周五 18:00", true)}
        ${t("清理临时分支", "idle", "已暂停")}
        ${t("月度账单对账", "error", "上次失败 · 12-01")}
      </div>
      <div class="cs-foot"><div class="cs-item" style="cursor:default"><span class="lbl muted" style="font-size:12px">登录时启动 Code Puppy</span><span class="ui-switch" role="switch" aria-checked="true"></span></div></div>
    </aside>`;
  }

  function setSide(a) {
    const it = (i, n, extra = "") => `<div class="cs-item${on(a, n)}">${ic(i, "s14")}<span class="lbl">${n}</span>${extra}</div>`;
    return `<aside class="cs">
      <div class="cs-h"><button class="ui-iconbtn back" aria-label="返回">${ic("arrow-left")}</button><b>设置</b></div>
      ${SEARCH}
      <div class="cs-body">
        <div class="cs-sec">通用</div>
        ${it("settings", "常规")}${it("sun", "外观")}${it("bell", "通知")}${it("keyboard", "快捷键")}
        <div class="cs-sec">账户</div>
        ${it("gauge", "账户与用量")}${it("cpu", "模型与服务商")}
        <div class="cs-sec">安全</div>
        ${it("shield", "运行权限")}${it("wrench", "工具权限")}${it("globe", "联网批准")}
        <div class="cs-sec">数据</div>
        ${it("notebook", "存储与记忆")}${it("cpu", "运行环境")}${it("activity", "诊断与恢复", `<span class="ui-badge count warning num">2</span>`)}
      </div>
    </aside>`;
  }

  // 与 DesktopMode 一一对应:chat | extensions | automations | settings
  const SIDES = { chat: chatSide, extensions: hubSide, automations: autoSide, settings: setSide };

  function ring(p) {
    const c = 2 * Math.PI * 5.5, len = (p / 100) * c;
    return `<svg class="ring" viewBox="0 0 14 14"><circle cx="7" cy="7" r="5.5" fill="none" stroke="var(--a-bg-inset)" stroke-width="2"/><circle cx="7" cy="7" r="5.5" fill="none" stroke="var(--a-info)" stroke-width="2" stroke-linecap="round" stroke-dasharray="${len.toFixed(1)} ${c.toFixed(1)}" transform="rotate(-90 7 7)"/></svg>`;
  }

  document.querySelectorAll(".fr[data-mode]").forEach((fr) => {
    const mode = fr.dataset.mode;
    const [crumb, cur] = (fr.dataset.title || "").split("|");
    const title = cur ? `<div class="tb-title"><span class="crumb">${crumb}</span>${ic("chevron-right", "s12 faint")}<span class="ellipsis">${cur}</span></div>` : crumb ? `<div class="tb-title">${crumb}</div>` : "";
    const act = fr.dataset.activity ? `<button class="ui-activity${fr.dataset.activityOpen ? " is-open" : ""}">${ring(+fr.dataset.activityP || 46)}<span>${fr.dataset.activity}</span></button>` : "";
    const probs = fr.dataset.problems ? `<button class="ui-badge warning num" style="height:24px;margin-right:4px">${ic("circle-alert", "s12")}问题 ${fr.dataset.problems}</button>` : "";
    const menu = mode === "chat" && cur ? `<button class="ui-iconbtn" aria-label="会话菜单:导出与统计">${ic("more")}</button>` : "";
    const right = mode === "chat" ? `${menu}<button class="ui-iconbtn${fr.dataset.rail === "open" ? " is-on" : ""}" aria-label="右栏">${ic("panel-right")}</button>` : "";
    const tb = `<div class="tb"><div class="tl"><i></i><i></i><i></i></div>${title}<div class="tb-right">${probs}${act}${right}</div></div>`;
    const rb = (m, i, label, badge = "") => `<button class="rail-btn${mode === m ? " is-on" : ""}" aria-label="${label}">${ic(i, "s18")}${badge}</button>`;
    const rail = `<nav class="rail">${rb("chat", "message", "对话")}${rb("extensions", "blocks", "定制")}${rb("automations", "clock", "自动化", `<span class="ui-badge count num">1</span>`)}<div class="rail-grow"></div>${rb("settings", "settings", "设置")}<span class="avatar" aria-label="账户">J</span></nav>`;
    fr.insertAdjacentHTML("afterbegin", tb + rail);
    const side = fr.dataset.side || (SIDES[mode] ? mode : "");
    const box = fr.querySelector(".box");
    if (box && SIDES[side]) box.insertAdjacentHTML("afterbegin", SIDES[side](fr.dataset.active || ""));
  });
})();
