// 评审稿渲染自检:Chromium 无头渲染 frames.html,浅色 / 深色 × 1440×900 / 1280×800,两个示例扩展包各审一遍。
// 逐项检查:锚点、横向溢出、被裁切的文字与弹层、图标引用、文字对比度、滚动容器真的可滚、键盘可达与无名按钮、
// 外部请求数、界面文字里不出现上游品牌,以及本稿的六条硬要求:
//   ① 工具表格顶栏只有搜索和紧挨着它的一个连接器筛选,不出现权限下拉或内部标识;
//   ② 每个工具行都有风险标签;
//   ③ 能力与工具的主标题是中文(或品牌名),不是内部标识;页面上不出现空格拼接的标识墙,也没有重复的「提供的工具」;
//   ④ 扩展包页面没有「工具 / N」式的大数字卡;
//   ⑤ 信息层级(r1):头部下面只有一排页签,只含 连接器 / 工具 / 技能 / 助手 / 调用记录,没有「设置」;
//      每类东西只出现在自己的页签里,页签计数与内容一致,没有空类别页签,头部有元信息行,同一时刻只显示一个面板;
//   ⑥ 权限列几何(r1,r2 扩到只读规则):每张工具表里所有权限下拉与只读权限规则同为 128 宽、同一条右边线(差 ≤ 1px),
//      下拉只用 自动免问 / 跟随默认 / 始终启用 / 每次询问 / 停用,规则只用 允许 / 每次询问 / 禁止,「权限」表头与它们右对齐;
//   ⑤ 在 r2 扩到技能、助手详情:页签只能是各自约定的几个,计数与内容一致,头部上方有返回所在频道的链接、右侧开关 + ⋯,正文页签是排好版的 Markdown(不贴 YAML 头);
//   ⑦ 频道列表(r2):技能、助手频道只列单个技能 / 助手,卡片有中文名、一句真实用途(不截断、不是类别词)、来源标签;
//      标题下面直接是分组(没有说明副标题),卡片外没有游离的标签条,没有空分组,分组计数与卡片数一致,
//      卡片等高、两列等宽、动作位定宽;任何画框都不露本机路径,不露内部档位与黑白名单。
// 再在新页面里实际操作:切换示例、开关连接器、PitchBook 登录态、逐个切页签、⋯ 菜单键盘、密钥显隐、Markdown 预览/源码、启动页图标、
// 频道里「允许」项目技能、技能 / 助手详情逐个页签与开关。
// 用法:node docs/design/2026-12-10-037-ux-frames/verify-render.mjs [截图目录]
//      FRAMES=<同目录下另一个文件> 用于反向验证(故意改坏的副本必须被判红)
import { createRequire } from "node:module";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const require = createRequire(path.join(here, "../../../packages/ui-mac/package.json"));
const { chromium } = require("playwright-core");
const shotDir = process.argv[2] || "";
if (shotDir) fs.mkdirSync(shotDir, { recursive: true });

const ANCHORS = [
  "multi-connector-detail", "multi-connector-key", "multi-connector-tools", "multi-connector-skills", "multi-connector-agents", "multi-connector-calls", "multi-connector-settings",
  "hub-skills-list", "hub-agents-list", "hub-skill-detail", "hub-agent-detail",
  "startup-screen", "startup-failed", "file-preview-code-and-md", "file-preview-code", "file-preview-md", "file-preview-image",
];
const SIZES = [{ w: 1440, h: 900 }, { w: 1280, h: 800 }];
const THEMES = ["light", "dark"];
const KEYS = ["missingAnchors", "brokenLinks", "missingIcons", "clippedText", "clippedPopovers", "lowContrast", "scroll", "a11y", "upstreamName", "tableBar", "riskTag", "titles", "kpi", "hierarchy", "selectGeom", "hubList"];

function audit(anchors) {
  const out = { overflowX: 0, frames: 0, scrollBoxes: 0, toolRows: 0, capRows: 0, packPages: 0, entityPages: 0, hubLists: 0, permSelects: 0 };
  for (const k of ["missingAnchors", "brokenLinks", "missingIcons", "clippedText", "clippedPopovers", "lowContrast", "scroll", "a11y", "upstreamName", "tableBar", "riskTag", "titles", "kpi", "hierarchy", "selectGeom", "hubList"]) out[k] = [];
  const de = document.documentElement;
  out.overflowX = de.scrollWidth - de.clientWidth;
  out.frames = document.querySelectorAll(".fr").length;
  for (const id of anchors) {
    const el = document.getElementById(id);
    if (!el) out.missingAnchors.push(id);
    else if (!el.querySelector(".fr, figure.cmp") && !(el.nextElementSibling && el.nextElementSibling.querySelector(".fr"))) out.missingAnchors.push(id + "(无画面)");
  }
  document.querySelectorAll('a[href^="#"]').forEach((a) => { const id = a.getAttribute("href").slice(1); if (id && !document.getElementById(id)) out.brokenLinks.push(id); });
  document.querySelectorAll("use").forEach((u) => { const h = u.getAttribute("href"); if (!document.querySelector(h)) out.missingIcons.push(h); });
  document.querySelectorAll("img").forEach((im) => { if (!im.complete || !im.naturalWidth) out.missingIcons.push("img " + im.getAttribute("src")); });

  const visible = (el) => { const s = getComputedStyle(el); return s.display !== "none" && s.visibility !== "hidden" && el.getClientRects().length > 0 && !el.closest("[hidden]"); };
  const clipAncestor = (el) => { for (let p = el.parentElement; p; p = p.parentElement) { const s = getComputedStyle(p); if (s.overflowX !== "visible" || s.overflow === "hidden") return p; } return null; };
  const label = (el) => (el.id ? "#" + el.id : el.className && typeof el.className === "string" ? "." + el.className.split(" ").slice(0, 2).join(".") : el.tagName.toLowerCase()) + " «" + (el.textContent || el.getAttribute("aria-label") || "").trim().slice(0, 24) + "»";
  const where = (el) => { const f = el.closest("[data-shot], section[id]"); const pk = el.closest("[data-pack]"); return (f ? f.dataset.shot || f.id : "?") + (pk ? "/" + pk.dataset.pack : ""); };

  // 文字被横向裁切(不含明确用省略号截断的元素与有意横向滚动的代码视图)
  const textEls = [...document.querySelectorAll("body *")].filter((el) => visible(el) && [...el.childNodes].some((n) => n.nodeType === 3 && n.textContent.trim()));
  for (const el of textEls) {
    if (el.closest(".ellipsis, .lbl, .nm, .grow, .ttl, svg, .ui-cmd, .tb-title, .fx-bar, [data-allow-clip]")) continue;
    const st = getComputedStyle(el);
    if (st.textOverflow === "ellipsis") continue;
    const r = el.getBoundingClientRect();
    const c = clipAncestor(el);
    if (!c) continue;
    const cr = c.getBoundingClientRect();
    if (r.right > cr.right + 1.5 && r.left < cr.right && r.top < cr.bottom && r.bottom > cr.top) out.clippedText.push(where(el) + " " + label(el) + ` (+${Math.round(r.right - cr.right)}px)`);
  }
  // 弹层必须完整可见
  document.querySelectorAll(".ui-pop:not(.static), .ui-popover:not(.static), .ui-scrim .ui-dialog").forEach((el) => {
    if (!visible(el)) return;
    const r = el.getBoundingClientRect();
    for (let p = el.parentElement; p; p = p.parentElement) {
      const s = getComputedStyle(p);
      if (s.overflow !== "visible" || s.overflowX !== "visible" || s.overflowY !== "visible") {
        const cr = p.getBoundingClientRect();
        if (r.left < cr.left - 1 || r.right > cr.right + 1 || r.top < cr.top - 1 || r.bottom > cr.bottom + 1) { out.clippedPopovers.push(where(el) + " " + label(el)); break; }
      }
    }
  });
  // 滚动容器
  document.querySelectorAll("[data-scroll-check]").forEach((el) => {
    if (!visible(el)) return;
    out.scrollBoxes++;
    const s = getComputedStyle(el);
    if (!["auto", "scroll"].includes(s.overflowY)) out.scroll.push(`${where(el)} ${label(el)} overflow-y=${s.overflowY}`);
    if (!(el.scrollHeight > el.clientHeight + 1)) out.scroll.push(`${where(el)} ${label(el)} 内容不够高 ${el.scrollHeight}/${el.clientHeight}`);
  });
  // 键盘与读屏
  const named = (el) => (el.getAttribute("aria-label") || el.getAttribute("aria-labelledby") || el.textContent.trim() || el.getAttribute("placeholder") || (el.id && document.querySelector(`label[for="${el.id}"]`)) || "").toString().trim().length > 0;
  document.querySelectorAll('button, a[href], input, [role=button], [role=checkbox], [role=switch], [role=radio], [role=tab], [role=menuitem], [role=separator][tabindex]').forEach((el) => {
    if (!visible(el) || el.closest(".fx-bar")) return;
    if (!named(el)) out.a11y.push(`${where(el)} 无名 ${label(el)}`);
    const role = el.getAttribute("role");
    const native = ["BUTTON", "A", "INPUT"].includes(el.tagName);
    if (!native && ["checkbox", "switch", "button"].includes(role) && el.tabIndex < 0) out.a11y.push(`${where(el)} 不可聚焦 ${label(el)}`);
    if (el.hasAttribute("aria-haspopup") && !el.hasAttribute("aria-expanded")) out.a11y.push(`${where(el)} 缺 aria-expanded ${label(el)}`);
  });
  document.querySelectorAll("[role=tablist]").forEach((tl) => { if (visible(tl) && ![...tl.querySelectorAll("[role=tab]")].some((t) => t.tabIndex >= 0)) out.a11y.push(`${where(tl)} 页签组没有可聚焦的页签`); });
  document.querySelectorAll("[aria-haspopup=menu][aria-expanded=true]").forEach((t) => { if (!visible(t)) return; const menu = t.parentElement.querySelector("[role=menu]"); if (!menu || !visible(menu)) out.a11y.push(`${where(t)} 菜单标为展开但看不到`); });

  // 上游品牌
  document.querySelectorAll(".fr, figure.cmp").forEach((f) => {
    const t = (f.innerText || "") + " " + [...f.querySelectorAll("*")].map((e) => [...e.attributes].map((a) => a.value).join(" ")).join(" ");
    const m = t.match(/opencode|\.config\/opencode/i);
    if (m) out.upstreamName.push(`${where(f)} «${m[0]}»`);
  });

  // ① 工具表格顶栏:只有搜索 + 至多一个筛选;不出现权限值或内部标识
  document.querySelectorAll(".fr .ui-table-bar").forEach((bar) => {
    if (!visible(bar)) return;
    const sels = bar.querySelectorAll(".ui-select");
    const t = bar.innerText;
    if (!bar.querySelector(".ui-input--search")) out.tableBar.push(`${where(bar)} 顶栏没有搜索`);
    if (sels.length > 1) out.tableBar.push(`${where(bar)} 顶栏有 ${sels.length} 个下拉`);
    const bad = t.match(/询问|启用|停用|默认|codepuppy-|[a-z]+_[a-z_]+/);
    if (bad) out.tableBar.push(`${where(bar)} 顶栏出现 «${bad[0]}»`);
    // 筛选紧挨在搜索右侧(不悬在右端)
    const sr = bar.querySelector(".ui-input--search")?.getBoundingClientRect();
    if (sr && sels.length === 1) { const gap = sels[0].getBoundingClientRect().left - sr.right; if (gap < 4 || gap > 16) out.tableBar.push(`${where(bar)} 筛选离搜索 ${Math.round(gap)}px`); }
  });
  // ② 工具行都有风险标签;③ 主标题是中文或品牌名
  const cjkOrBrand = (s) => /[一-鿿]/.test(s) || /^(PitchBook|Word|Excel|PowerPoint|PDF|GitHub)/.test(s);
  const ownText = (el) => [...el.childNodes].filter((n) => n.nodeType === 3).map((n) => n.textContent).join("").trim();
  document.querySelectorAll(".fr [data-tools-table] tbody tr:not(.grp)").forEach((tr) => {
    if (!visible(tr)) return;
    out.toolRows++;
    if (!tr.querySelector(".ui-risk")) out.riskTag.push(`${where(tr)} «${tr.innerText.trim().slice(0, 16)}» 没有风险标签`);
  });
  document.querySelectorAll(".fr [data-title-check]").forEach((el) => {
    if (!visible(el)) return;
    const t = ownText(el.matches("td") ? el.querySelector(".nm") : el);
    if (el.closest(".sg.cap")) out.capRows++;
    if (!cjkOrBrand(t)) out.titles.push(`${where(el)} 主标题 «${t.slice(0, 24)}» 不是中文`);
    const ds = el.closest("td, .l")?.querySelector(".ds, .s");
    if (!ds || !ds.textContent.trim()) out.titles.push(`${where(el)} «${t}» 没有一句介绍`);
  });
  document.querySelectorAll(".fr [data-pack]").forEach((pg) => {
    if (!visible(pg)) return;
    const t = pg.innerText;
    const wall = t.match(/(?:[a-z0-9]+(?:-[a-z0-9]+){1,} +){2,}[a-z0-9]+(?:-[a-z0-9]+)+/);
    if (wall) out.titles.push(`${where(pg)} 标识墙 «${wall[0].slice(0, 40)}»`);
    if (/提供的工具/.test(t)) out.titles.push(`${where(pg)} 出现重复的「提供的工具」`);
    // ④ 没有「工具 / N」式大数字卡
    if (pg.querySelector(".ui-kpi")) out.kpi.push(`${where(pg)} 有 KPI 大数字卡`);
    [...pg.querySelectorAll("*")].forEach((el) => { if (el.innerText !== undefined && visible(el) && /^工具\s*[\/／]?\s*\d+$/.test(el.innerText.trim()) && parseFloat(getComputedStyle(el).fontSize) >= 18) out.kpi.push(`${where(pg)} «${el.innerText.trim()}»`); });
  });

  // ⑤ 信息层级:详情页(扩展包、技能、助手)只有一排页签,每类东西只在自己的页签里
  const KINDS = {
    pack: { conns: ["连接器", "[data-conn]"], tools: ["工具", "tr[data-tool]"], skills: ["技能", "[data-cap]"], agents: ["助手", "[data-cap]"], calls: ["调用记录", "tr[data-call]"] },
    skill: { doc: ["指令说明", null], tools: ["工具与依赖", "tr[data-tool], [data-dep]"], files: ["附带文件", "[data-file]"] },
    agent: { role: ["角色设定", null], tools: ["工具与权限", "tr[data-tool]"], skills: ["预载技能", "[data-cap]"] },
  };
  const BACK = { skill: "hub-skills-list", agent: "hub-agents-list" };
  const YAML = /^\s*---\s*$|^\s*(name|description|allowed-tools|model|tools|mode|permission)\s*:/m;
  document.querySelectorAll(".fr [data-pack], .fr [data-entity]").forEach((pg) => {
    if (!visible(pg)) return;
    const kind = pg.dataset.pack ? "pack" : pg.dataset.entity;
    const K = KINDS[kind];
    const w = where(pg);
    if (!K) { out.hierarchy.push(`${w} 不认识的详情页 ${kind}`); return; }
    if (kind === "pack") out.packPages++; else out.entityPages++;
    const lists = pg.querySelectorAll("[role=tablist]");
    if (lists.length !== 1) { out.hierarchy.push(`${w} 页签栏 ${lists.length} 排`); return; }
    const list = lists[0];
    const head = pg.querySelector(".ui-entity");
    if (!head || head.compareDocumentPosition(list) !== Node.DOCUMENT_POSITION_FOLLOWING) out.hierarchy.push(`${w} 页签栏不在头部下面`);
    // 头部与页签之间不夹别的内容
    for (let el = head?.nextElementSibling; el && el !== list; el = el.nextElementSibling) out.hierarchy.push(`${w} 头部与页签之间夹着 «${(el.innerText || "").trim().slice(0, 16)}»`);
    const meta = head?.querySelector(".meta")?.innerText || "";
    if (kind === "pack" ? !/v\d+\.\d+/.test(meta) : !/来自扩展包/.test(meta) || !/生效范围/.test(meta)) out.hierarchy.push(`${w} 头部缺元信息行`);
    if (kind !== "pack") {
      const back = pg.querySelector(".ui-crumbs a");
      if (!back || back.getAttribute("href") !== "#" + BACK[kind] || !(back.compareDocumentPosition(head) & Node.DOCUMENT_POSITION_FOLLOWING)) out.hierarchy.push(`${w} 头部上方缺返回所在频道的链接`);
      if (!head.querySelector(".acts [role=switch]") || !head.querySelector(".acts [data-menu]")) out.hierarchy.push(`${w} 头部右侧应为开关 + ⋯`);
    }
    const tabs = [...list.querySelectorAll("[role=tab]")];
    const ids = tabs.map((t) => t.dataset.panel);
    const names = tabs.map((t) => ownText(t));
    if (new Set(ids).size !== ids.length) out.hierarchy.push(`${w} 页签重复 ${ids.join(",")}`);
    tabs.forEach((t, i) => {
      const def = K[ids[i]];
      if (!def || def[0] !== names[i]) out.hierarchy.push(`${w} 多余或改名的页签 «${names[i]}»`);
      const cnt = t.querySelector(".cnt");
      const panel = pg.querySelector(`[role=tabpanel][data-panel="${ids[i]}"]`);
      if (!panel) { out.hierarchy.push(`${w} «${names[i]}» 没有面板`); return; }
      if (def && def[1] === null) {
        // 正文页签:渲染后的 Markdown,不是原样贴出的 YAML 头
        const pr = panel.querySelector(".ui-prose");
        if (!pr || !pr.querySelector("h2")) out.hierarchy.push(`${w} «${names[i]}» 不是排好版的正文`);
        else if (YAML.test(pr.innerText)) out.hierarchy.push(`${w} «${names[i]}» 贴出了 YAML 头`);
      }
      if (cnt && def && def[1]) {
        const n = panel.querySelectorAll(def[1]).length;
        if (+cnt.textContent !== n) out.hierarchy.push(`${w} «${names[i]}» 计数 ${cnt.textContent} ≠ 内容 ${n}`);
        if (getComputedStyle(cnt).fontVariantNumeric.indexOf("tabular-nums") < 0) out.hierarchy.push(`${w} «${names[i]}» 计数不是等宽数字`);
        if (!(kind === "pack" && ids[i] === "tools") && n === 0) out.hierarchy.push(`${w} 空类别也出了页签 «${names[i]}»`);
      }
    });
    if (names.includes("设置")) out.hierarchy.push(`${w} 还有「设置」页签`);
    // 每类条目只能出现在自己的面板里(连接器不在工具 / 技能 / 设置里再出现一次)
    for (const [id, [label, sel]] of Object.entries(K)) {
      if (!sel) continue;
      const allowed = Object.entries(K).filter(([, d]) => d[1] === sel).map(([x]) => x);
      pg.querySelectorAll(sel).forEach((el) => {
        const own = el.closest("[role=tabpanel]")?.dataset.panel;
        if (!allowed.includes(own)) out.hierarchy.push(`${w} ${label}条目出现在「${K[own]?.[0] || "页签外"}」`);
      });
    }
    pg.querySelectorAll(".sg-title, .sec-h").forEach((h) => out.hierarchy.push(`${w} 页签外另起小节标题 «${h.innerText.trim().slice(0, 12)}»`));
    // 同一时刻只显示一个面板,且与选中的页签一致
    const shown = [...pg.querySelectorAll("[role=tabpanel]")].filter((x) => !x.hidden).map((x) => x.dataset.panel);
    const sel = tabs.find((t) => t.getAttribute("aria-selected") === "true")?.dataset.panel;
    if (shown.length !== 1 || shown[0] !== sel) out.hierarchy.push(`${w} 显示的面板 ${shown.join(",")} 与选中页签 ${sel} 不一致`);
  });
  // ⑥ 权限列几何:每张工具表单独量;可改的权限下拉与只读的权限规则同宽、同一条右边线
  const spread = (a) => (a.length ? Math.max(...a) - Math.min(...a) : 0);
  document.querySelectorAll(".fr [data-tools-table]").forEach((tb) => {
    if (!visible(tb)) return;
    const ctrls = [...tb.querySelectorAll("tbody .ui-select, tbody .ui-rule")].filter(visible);
    out.permSelects += ctrls.length;
    if (!ctrls.length) return;
    const rs = ctrls.map((s) => s.getBoundingClientRect());
    const dw = spread(rs.map((r) => r.width)), dr = spread(rs.map((r) => r.right));
    if (dw > 1) out.selectGeom.push(`${where(tb)} 权限列控件宽度相差 ${dw.toFixed(1)}px (${[...new Set(rs.map((r) => Math.round(r.width)))].join("/")})`);
    if (dr > 1) out.selectGeom.push(`${where(tb)} 权限列控件右边线相差 ${dr.toFixed(1)}px`);
    if (rs.some((r) => Math.abs(r.width - 128) > 1)) out.selectGeom.push(`${where(tb)} 权限列控件不是 128 宽`);
    const SELECT_LABELS = ["自动免问", "跟随默认", "始终启用", "每次询问", "停用"], RULE_LABELS = ["允许", "每次询问", "禁止"];
    ctrls.forEach((s) => { const t = s.innerText.trim(); const ok = s.matches(".ui-rule") ? RULE_LABELS.includes(t) : SELECT_LABELS.includes(t); if (!ok) out.selectGeom.push(`${where(tb)} 权限标签不在约定的写法里 «${t}»`); });
    const th = [...tb.querySelectorAll("thead th")].find((x) => x.innerText.trim() === "权限");
    if (!th) out.selectGeom.push(`${where(tb)} 缺「权限」表头`);
    else { const rg = document.createRange(); rg.selectNodeContents(th); const d = Math.abs(rg.getBoundingClientRect().right - rs[0].right); if (d > 1.5) out.selectGeom.push(`${where(tb)} 「权限」表头没和权限列右对齐 (${d.toFixed(1)}px)`); }
  });
  // ⑦ 频道列表(技能、助手):只列单个技能 / 助手;每张卡片一句真实用途与来源;标题下没有说明副标题,卡片外没有游离的标签条;卡片等高、两列等宽、动作位定宽
  const CAT_WORDS = ["技能", "助手", "连接器", "扩展包"];
  const RAW_PATH = /~\/|\/Library\/|Application Su|\/Users\//;
  document.querySelectorAll(".fr [data-hub-list]").forEach((pg) => {
    if (!visible(pg)) return;
    out.hubLists++;
    const w = where(pg), ch = pg.dataset.hubList;
    const inner = pg.querySelector(".page-in");
    const ph = inner.querySelector(":scope > .page-h");
    if (!ph || !ph.querySelector("h1") || !ph.querySelector(".ui-input--search") || !ph.querySelector("[aria-haspopup=menu]") || !/检查更新/.test(ph.innerText)) out.hubList.push(`${w} 顶栏应为 标题 + 搜索 + 添加 ▾ + 检查更新`);
    if (ph && !ph.nextElementSibling?.matches(".sec-h")) out.hubList.push(`${w} 标题下面不是分组,而是 «${(ph.nextElementSibling?.innerText || "").trim().slice(0, 20)}»`);
    if (!inner.lastElementChild?.matches(".ui-catalog")) out.hubList.push(`${w} 页面末尾不是卡片网格,而是 «${(inner.lastElementChild?.innerText || "").trim().slice(0, 20)}»`);
    [...inner.querySelectorAll("*")].forEach((el) => { if (el.closest("[data-card], [role=menu]")) return; const t = ownText(el); if (el.matches("p") || /[。！？]$/.test(t)) out.hubList.push(`${w} 说明文字 «${(t || el.innerText).trim().slice(0, 24)}»`); });
    inner.querySelectorAll(".ui-badge, .ui-filter-chip, .ui-filterbar, .ui-seg, .ui-status").forEach((el) => { if (!el.closest("[data-card]")) out.hubList.push(`${w} 卡片外的标签条 «${el.innerText.trim().slice(0, 12)}»`); });
    inner.querySelectorAll(".sec-h").forEach((h) => { const cat = h.nextElementSibling; const n = cat?.matches(".ui-catalog") ? cat.querySelectorAll("[data-card]").length : 0; const c = h.querySelector(".cnt"); if (!n) out.hubList.push(`${w} 空分组 «${ownText(h)}»`); else if (!c || +c.textContent !== n) out.hubList.push(`${w} 分组 «${ownText(h)}» 计数 ${c?.textContent} ≠ ${n}`); });
    const cards = [...inner.querySelectorAll("[data-card]")];
    if (!cards.length) out.hubList.push(`${w} 没有卡片`);
    cards.forEach((cd) => {
      const nm = cd.querySelector(".nm .t"), ds = cd.querySelector(".ds");
      const n = nm?.textContent.trim() || "", d = ds?.textContent.trim() || "";
      if (cd.dataset.kind !== ch) out.hubList.push(`${w} «${n}» 不是单个${ch === "skill" ? "技能" : "助手"}(${cd.dataset.kind})`);
      if (/个连接器|个技能|个助手|个工具|扩展包/.test(n + " " + d)) out.hubList.push(`${w} «${n}» 像一整个扩展包`);
      if (!/[一-鿿]/.test(n) || /^[a-z0-9-]+$/.test(n)) out.hubList.push(`${w} 卡片标题 «${n}» 不是中文名`);
      if (d.length < 6 || CAT_WORDS.includes(d)) out.hubList.push(`${w} «${n}» 的用途只有 «${d}»`);
      if (RAW_PATH.test(cd.innerText)) out.hubList.push(`${w} «${n}» 露出本机路径`);
      if (ds && ds.scrollWidth > ds.clientWidth + 1) out.hubList.push(`${w} «${n}» 用途被截断`);
      if (nm && nm.scrollWidth > nm.clientWidth + 1) out.hubList.push(`${w} «${n}» 标题被截断`);
      const grp = cd.closest(".ui-catalog")?.previousElementSibling;
      if (!(grp && /推荐/.test(grp.textContent)) && !cd.querySelector(".ui-badge.src")) out.hubList.push(`${w} «${n}» 没有来源标签`);
    });
    const rs = cards.map((c) => c.getBoundingClientRect());
    if (spread(rs.map((r) => r.height)) > 1) out.hubList.push(`${w} 卡片高度不一 (${[...new Set(rs.map((r) => Math.round(r.height)))].join("/")})`);
    const acts = cards.map((c) => c.querySelector(".act")?.getBoundingClientRect().width || 0);
    if (spread(acts) > 1) out.hubList.push(`${w} 动作位宽度不一 (${[...new Set(acts.map(Math.round))].join("/")})`);
    const cols = {};
    rs.forEach((r) => { const k = Math.round(r.left); (cols[k] = cols[k] || []).push(r); });
    if (cards.length > 1 && Object.keys(cols).length !== 2) out.hubList.push(`${w} 卡片不是两列 (${Object.keys(cols).length} 列)`);
    Object.values(cols).forEach((col) => { if (spread(col.map((r) => r.width)) > 1) out.hubList.push(`${w} 同一列卡片宽度不一`); });
    if (/codepuppy-(ask|readonly|automation)|黑名单|白名单|allowlist|denylist/i.test(pg.innerText)) out.hubList.push(`${w} 露出内部档位或黑白名单`);
  });
  // 全部画框:不露本机路径;描述不是一个类别词
  document.querySelectorAll(".fr").forEach((f) => { if (RAW_PATH.test(f.innerText)) out.hubList.push(`${where(f)} 露出本机路径`); });
  document.querySelectorAll(".fr .ds, .fr .sr-row .s, .fr .ui-entity .sum").forEach((el) => { if (visible(el) && CAT_WORDS.includes(el.textContent.trim())) out.hubList.push(`${where(el)} 描述只有一个词 «${el.textContent.trim()}»`); });

  // 文字对比度(合成半透明背景)
  const parse = (c) => { const m = c.match(/rgba?\(([^)]+)\)/); if (!m) return null; const p = m[1].split(/[ ,/]+/).filter(Boolean).map(Number); return { r: p[0], g: p[1], b: p[2], a: p.length > 3 ? p[3] : 1 }; };
  const lum = (c) => { const f = (v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4); }; return 0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b); };
  const blend = (top, bot) => ({ r: top.r * top.a + bot.r * (1 - top.a), g: top.g * top.a + bot.g * (1 - top.a), b: top.b * top.a + bot.b * (1 - top.a), a: 1 });
  const bgOf = (el) => { const stack = []; for (let p = el; p; p = p.parentElement) { const s = getComputedStyle(p); const c = parse(s.backgroundColor); if (c && c.a > 0) { stack.push(c); if (c.a >= 1) break; } if (s.backgroundImage && s.backgroundImage !== "none") return null; } let base = { r: 255, g: 255, b: 255, a: 1 }; if (document.documentElement.dataset.theme === "dark") base = { r: 11, g: 11, b: 13, a: 1 }; for (let i = stack.length - 1; i >= 0; i--) base = blend(stack[i], base); return base; };
  const seen = new Set();
  for (const el of textEls) {
    if (el.closest("svg, .ui-skel, [aria-disabled=true], [disabled], [data-allow-contrast]")) continue;
    const s = getComputedStyle(el);
    if (parseFloat(s.opacity) < 1) continue;
    const fg = parse(s.color); const bg = bgOf(el);
    if (!fg || !bg) continue;
    const f = fg.a < 1 ? blend(fg, bg) : fg;
    const L1 = lum(f), L2 = lum(bg);
    const ratio = (Math.max(L1, L2) + 0.05) / (Math.min(L1, L2) + 0.05);
    const big = parseFloat(s.fontSize) >= 18.66 || (parseFloat(s.fontSize) >= 14 && +s.fontWeight >= 700);
    if (ratio < (big ? 3 : 4.5)) { const k = where(el) + label(el); if (!seen.has(k)) { seen.add(k); out.lowContrast.push(`${where(el)} ${label(el)} ${ratio.toFixed(2)}:1`); } }
  }
  return out;
}

function findChromium() {
  if (process.env.CHROMIUM_PATH) return process.env.CHROMIUM_PATH;
  const cache = path.join(os.homedir(), "Library/Caches/ms-playwright");
  const cands = [];
  if (fs.existsSync(cache)) for (const d of fs.readdirSync(cache).sort().reverse()) {
    if (d.startsWith("chromium_headless_shell-")) cands.push(path.join(cache, d, "chrome-headless-shell-mac-arm64/chrome-headless-shell"));
    if (d.startsWith("chromium-")) cands.push(path.join(cache, d, "chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing"));
  }
  cands.push("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome");
  return cands.find((c) => fs.existsSync(c));
}
let browser;
const launchOpts = { ignoreDefaultArgs: ["--hide-scrollbars"] };
try { browser = await chromium.launch(launchOpts); } catch { browser = await chromium.launch({ ...launchOpts, executablePath: findChromium() }); }

async function openPage(w, h, theme) {
  const ctx = await browser.newContext({ viewport: { width: w + 96, height: h + 160 }, deviceScaleFactor: 1, reducedMotion: "reduce" });
  const external = [];
  await ctx.route("**/*", (route) => { const u = route.request().url(); if (u.startsWith("file:") || u.startsWith("data:") || u.startsWith("blob:")) return route.continue(); external.push(u); return route.abort(); });
  const p = await ctx.newPage();
  const errors = [];
  p.on("pageerror", (e) => errors.push(String(e)));
  p.on("console", (m) => m.type() === "error" && errors.push(m.text()));
  await p.goto(pathToFileURL(path.join(here, process.env.FRAMES || "frames.html")).href + `?theme=${theme}&size=${w}`);
  await p.waitForFunction(() => document.documentElement.dataset.ready === "1");
  await p.waitForTimeout(250);
  await p.addStyleTag({ content: ".fx-bar { position: static !important; }" });
  return { ctx, p, errors, external };
}
async function shoot(p, s, file) {
  await p.mouse.move(1, 1);
  await s.scrollIntoViewIfNeeded();
  await s.evaluate((el) => el.querySelectorAll(".ui-scrollable, .code-scroll").forEach((e) => { const t = e.scrollTop; e.style.overflowY = "hidden"; void e.offsetWidth; e.style.overflowY = ""; e.scrollTop = t; }));
  await p.waitForTimeout(60);
  await s.screenshot({ path: file });
}
const merge = (r, rr, tag) => { r.scrollBoxes = Math.max(r.scrollBoxes, rr.scrollBoxes); r.toolRows += rr.toolRows; r.capRows += rr.capRows; r.packPages += rr.packPages; r.entityPages += rr.entityPages; r.hubLists += rr.hubLists; r.permSelects += rr.permSelects; for (const k of KEYS) for (const x of rr[k]) r[k].push(`[${tag}] ${x}`); };

let fail = 0;
for (const theme of THEMES) {
  for (const { w, h } of SIZES) {
    const { ctx, p, errors, external } = await openPage(w, h, theme);
    const r = await p.evaluate(audit, ANCHORS);
    // 截图:1440 全部入库;1280 只在 SHOTS_1280=1 时截(审计两种尺寸都跑)
    const shots = shotDir && (w === 1440 || process.env.SHOTS_1280);
    if (shots) {
      await p.mouse.move(1, 1);
      for (const s of await p.$$(w === 1440 ? "[data-shot]" : ".fx-frame[data-shot]")) await shoot(p, s, path.join(shotDir, `${theme}-${w}-${await s.evaluate((el) => el.dataset.shot)}.png`));
    }
    // 第二个示例:办公文档
    await p.click('#multi-connector-detail [data-scn="B"]');
    await p.waitForTimeout(120);
    merge(r, await p.evaluate(audit, []), "办公文档");
    if (shots) for (const id of ["pack-detail", "pack-tools", "pack-skills", "pack-calls"]) await shoot(p, await p.$(`[data-shot=${id}]`), path.join(shotDir, `${theme}-${w}-${id}-office.png`));
    await p.click('#multi-connector-detail [data-scn="A"]');
    // 技能 / 助手详情的其余页签:逐个切过去再审;「工具」页签入库截图
    for (const [shot, ids] of [["hub-skill-detail", ["tools", "files"]], ["hub-agent-detail", ["tools", "skills"]]]) {
      for (const id of ids) {
        await p.click(`[data-shot=${shot}] [role=tab][data-panel="${id}"]`);
        await p.waitForTimeout(60);
        merge(r, await p.evaluate(audit, []), `${shot}/${id}`);
        if (shotDir && w === 1440 && id === "tools") await shoot(p, await p.$(`[data-shot=${shot}]`), path.join(shotDir, `${theme}-${w}-${shot.replace("-detail", "-tools")}.png`));
      }
      await p.click(`[data-shot=${shot}] [role=tab]:first-child`);
    }
    // 频道「添加 ▾」菜单展开再审(弹层不能被裁掉)
    await p.click("[data-shot=hub-skills-list] .page-h [data-menu]");
    merge(r, await p.evaluate(audit, []), "添加菜单");
    await p.mouse.click(2, 2);
    // Markdown 源码视图
    await p.click('[data-shot=pv-md] [data-md="source"]');
    await p.waitForTimeout(60);
    merge(r, await p.evaluate(audit, []), "Markdown 源码");
    if (shotDir && w === 1440) await shoot(p, await p.$("[data-shot=pv-md]"), path.join(shotDir, `${theme}-${w}-pv-md-source.png`));
    await p.click('[data-shot=pv-md] [data-md="preview"]');
    // 打开扩展包 ⋯ 与 PitchBook 账户菜单再审一遍(弹层不能被卡片裁掉)
    await p.click('[data-shot=pack-detail] [data-pack="A"] .ui-entity [data-menu]');
    merge(r, await p.evaluate(audit, []), "扩展包菜单");
    await p.click('[data-shot=pack-detail] [data-conn="pb"] [data-menu]');
    merge(r, await p.evaluate(audit, []), "账户菜单");
    if (shotDir && w === 1440) await shoot(p, await p.$("[data-shot=pack-detail]"), path.join(shotDir, `${theme}-${w}-pack-detail-account-menu.png`));
    await p.mouse.click(2, 2);
    const bad = r.overflowX > 0 || KEYS.some((k) => r[k].length) || errors.length || external.length || r.toolRows === 0 || r.capRows === 0 || r.packPages === 0 || r.entityPages === 0 || r.hubLists === 0 || r.permSelects === 0;
    if (bad) fail++;
    console.log(`${bad ? "✗" : "✓"} ${theme} ${w}×${h} · 画框 ${r.frames} · 横向溢出 ${r.overflowX}px · 缺锚点 ${r.missingAnchors.length} · 断链 ${r.brokenLinks.length} · 缺图标 ${r.missingIcons.length} · 文字裁切 ${r.clippedText.length} · 弹层裁切 ${r.clippedPopovers.length} · 低对比 ${r.lowContrast.length} · 滚动容器 ${r.scrollBoxes} 个/问题 ${r.scroll.length} · 键盘与读屏 ${r.a11y.length} · 上游品牌 ${r.upstreamName.length} · 表格顶栏 ${r.tableBar.length} · 工具行 ${r.toolRows}/缺风险 ${r.riskTag.length} · 能力行 ${r.capRows}/标题问题 ${r.titles.length} · 大数字卡 ${r.kpi.length} · 详情页 ${r.packPages}+${r.entityPages}/层级问题 ${r.hierarchy.length} · 权限列控件 ${r.permSelects}/几何问题 ${r.selectGeom.length} · 频道列表 ${r.hubLists}/问题 ${r.hubList.length} · 外部请求 ${external.length} · 脚本错误 ${errors.length}`);
    // 同一问题在几轮审计里重复出现时只列一次
    for (const k of KEYS) for (const x of [...new Set(r[k].map((y) => y.replace(/^\[[^\]]*\] /, "")))].slice(0, 40)) console.log(`    ${k}: ${x}`);
    for (const u of external.slice(0, 5)) console.log(`    external: ${u}`);
    for (const e of errors.slice(0, 5)) console.log(`    error: ${e}`);
    await ctx.close();
  }
}

// ── 交互走查(浅色 1440,新页面) ──
{
  const { ctx, p, errors, external } = await openPage(1440, 900, "light");
  const checks = [];
  const ok = (name, cond, detail = "") => { checks.push(`${cond ? "✓" : "✗"} ${name}${detail ? " · " + detail : ""}`); if (!cond) fail++; };
  const q = (fn, ...a) => p.evaluate(fn, ...a);
  const D = '[data-shot=pack-detail] [data-pack="A"]';
  const badgeText = () => q((sel) => document.querySelector(sel + " [data-badge]").textContent.replace(/\s+/g, " ").trim(), D);

  ok("头部就绪度:2 / 3 个连接器可用", (await badgeText()) === "部分就绪2 / 3 个连接器可用", await badgeText());
  const rows = await q((sel) => [...document.querySelectorAll(sel + " [data-conn]")].map((r) => (r.querySelector(".st").innerText.replace(/\s+/g, " ").trim() + " | " + r.querySelector(".act").innerText.trim()).trim()), D);
  ok("四个连接器各一行:状态与动作", rows.length === 4 && rows[0].startsWith("已连接 6 个工具") && rows[0].endsWith("测试连接") && rows[1] === "待填密钥 | 填写密钥" && rows[2].startsWith("已连接 4 个工具 zian@firm.com") && rows[3] === "已停用 |", rows.join(" ; "));
  await p.click(`${D} [data-conn="wind"] [role=switch]`);
  ok("打开本机金融终端:等待打开 Wind 终端,头部 2 / 4", (await q((sel) => document.querySelector(sel + ' [data-conn="wind"] .st').innerText.trim(), D)) === "等待打开 Wind 终端" && (await badgeText()) === "部分就绪2 / 4 个连接器可用", await badgeText());
  await p.focus(`${D} [data-conn="wind"] [role=switch]`);
  await p.keyboard.press(" ");
  ok("空格关回本机金融终端", (await q((sel) => document.querySelector(sel + ' [data-conn="wind"] [role=switch]').getAttribute("aria-checked"), D)) === "false" && (await badgeText()) === "部分就绪2 / 3 个连接器可用");
  await p.click('#multi-connector-detail [data-pb="needs_login"]');
  ok("PitchBook 待登录:出现「去登录」,头部 1 / 3", (await q((sel) => document.querySelector(sel + ' [data-conn="pb"] .act').innerText.trim(), D)) === "去登录" && (await badgeText()) === "部分就绪1 / 3 个连接器可用");
  const toolsCnt = () => q((sel) => document.querySelector(sel + ' [data-tab-count="tools"]').textContent + "/" + document.querySelectorAll(sel + ' [role=tabpanel][data-panel="tools"] tr[data-tool]').length, D);
  ok("PitchBook 待登录:「工具」页签计数与表格同步变成 6", (await toolsCnt()) === "6/6", await toolsCnt());
  await p.click(`${D} [data-conn="pb"] [data-login]`);
  ok("点「去登录」后回到已连接", (await q((sel) => document.querySelector(sel + ' [data-conn="pb"] .st').innerText.replace(/\s+/g, " ").trim(), D)).startsWith("已连接 4 个工具") && (await badgeText()) === "部分就绪2 / 3 个连接器可用" && (await toolsCnt()) === "10/10", await toolsCnt());
  // ⋯ 菜单键盘
  await p.focus(`${D} .ui-entity [data-menu]`);
  await p.keyboard.press("Enter");
  ok("⋯ 回车打开并聚焦第一项", (await q(() => document.activeElement.textContent.trim())) === "检查更新");
  await p.keyboard.press("ArrowDown");
  ok("↓ 移到「停用整个扩展包」", (await q(() => document.activeElement.textContent.trim())) === "停用整个扩展包");
  await p.keyboard.press("Escape");
  ok("Esc 收起并把焦点还给 ⋯", await q(() => document.activeElement.matches("[data-menu]") && document.activeElement.getAttribute("aria-expanded") === "false"));
  // 切换示例
  await p.click('#multi-connector-tools [data-scn="B"]');
  const office = await q(() => ({ name: document.querySelector('[data-shot=pack-detail] [data-pack="B"] h2').textContent.trim(), groups: [...document.querySelectorAll('[data-shot=pack-tools] [data-pack="B"] tr.grp .grp-h')].map((g) => g.textContent.replace(/\s+/g, " ").trim()), total: document.querySelector('[data-shot=pack-tools] [data-pack="B"] .ui-table-foot').textContent.trim(), others: document.querySelector('#multi-connector-detail [data-scn="B"]').getAttribute("aria-checked") }));
  ok("切到办公文档:三个画框一起换", office.name.startsWith("办公文档已就绪") && office.others === "true", office.name);
  ok("办公文档工具按连接器分组,共 8 个", office.groups.includes("Excel 表格5 个工具") && office.total === "8 个工具", office.groups.join(" / ") + " · " + office.total);
  await p.click('#multi-connector-tools [data-scn="A"]');
  // 页签:一排,只含真有的类别;逐个切换只显示对应内容
  const tabsOf = (sel) => q((sel) => [...document.querySelectorAll(sel + " [role=tab]")].map((t) => t.innerText.replace(/\s+/g, " ").trim()), sel);
  ok("金融投研页签:连接器 4 · 工具 10 · 技能 2 · 助手 1 · 调用记录,没有「设置」", JSON.stringify(await tabsOf(D)) === JSON.stringify(["连接器 4", "工具 10", "技能 2", "助手 1", "调用记录"]), (await tabsOf(D)).join(" | "));
  const ITEMS = { conns: ["[data-conn]", 4], tools: ["tr[data-tool]", 10], skills: ["[data-cap]", 2], agents: ["[data-cap]", 1], calls: ["tr[data-call]", 8] };
  for (const [id, [item, n]] of Object.entries(ITEMS)) {
    await p.click(`${D} [role=tab][data-panel="${id}"]`);
    const st = await q(([sel, id, item]) => { const vis = (el) => el.getClientRects().length > 0 && !el.closest("[hidden]"); return { shown: [...document.querySelectorAll(sel + " [role=tabpanel]")].filter((x) => !x.hidden).map((x) => x.dataset.panel), items: [...document.querySelectorAll(sel + " " + item)].filter(vis).length, conns: [...document.querySelectorAll(sel + " [data-conn]")].filter(vis).length, sel: document.querySelector(sel + ` [role=tab][data-panel="${id}"]`).tabIndex }; }, [D, id, item]);
    ok(`点「${{ conns: "连接器", tools: "工具", skills: "技能", agents: "助手", calls: "调用记录" }[id]}」只显示这一类`, st.shown.length === 1 && st.shown[0] === id && st.items === n && (id === "conns" || st.conns === 0) && st.sel === 0, JSON.stringify(st));
  }
  await p.focus(`${D} [role=tab][data-panel="calls"]`);
  await p.keyboard.press("ArrowRight");
  ok("页签键盘:→ 从「调用记录」回到「连接器」", await q((sel) => document.activeElement.dataset.panel === "conns" && !document.querySelector(sel + ' [role=tabpanel][data-panel="conns"]').hidden, D));
  await p.click('#multi-connector-skills [data-scn="B"]');
  const B = '[data-shot=pack-detail] [data-pack="B"]';
  ok("办公文档页签:没有「助手」(它没有助手)", JSON.stringify(await tabsOf(B)) === JSON.stringify(["连接器 4", "工具 8", "技能 2", "调用记录"]), (await tabsOf(B)).join(" | "));
  ok("办公文档「调用记录」:空状态", await q(() => { const e = document.querySelector('[data-shot=pack-calls] [data-pack="B"] [data-calls-empty]'); return !!e && e.getClientRects().length > 0 && e.innerText.trim() === "还没有调用记录"; }));
  await p.click('#multi-connector-skills [data-scn="A"]');
  // 定制中心频道:技能、助手只列单个条目;左栏底部数扩展包
  const listInfo = (shot) => q((shot) => { const fr = document.querySelector(`[data-shot=${shot}]`); const pg = fr.querySelector("[data-hub-list]"); return { groups: [...pg.querySelectorAll(".sec-h")].map((h) => h.innerText.replace(/\s+/g, " ").trim()), kinds: [...new Set([...pg.querySelectorAll("[data-card]")].map((c) => c.dataset.kind))].join(), side: fr.querySelector(".cs-sec .grow").textContent.trim(), sideN: +fr.querySelector("[data-installed-count]").textContent, sideRows: fr.querySelectorAll(".cs-item[data-name]").length, on: fr.querySelector(".cs-item.is-on")?.textContent.trim() }; }, shot);
  const sl = await listInfo("hub-skills-list");
  ok("技能频道:已安装 9 · 推荐技能 3,卡片全是单个技能,左栏高亮「技能」", JSON.stringify(sl.groups) === JSON.stringify(["已安装 9", "推荐技能 3"]) && sl.kinds === "skill" && sl.on === "技能", JSON.stringify(sl));
  ok("左栏底部是「已安装扩展包」,计数等于列出的扩展包", sl.side === "已安装扩展包" && sl.sideN === sl.sideRows && sl.sideN === 21, `${sl.side} ${sl.sideN}/${sl.sideRows}`);
  const agl = await listInfo("hub-agents-list");
  ok("助手频道:只有「已安装 6」(推荐都已安装,整组不出现),卡片全是单个助手", JSON.stringify(agl.groups) === JSON.stringify(["已安装 6"]) && agl.kinds === "agent" && agl.on === "助手", JSON.stringify(agl.groups));
  const firstCard = () => q(() => { const cd = document.querySelector("[data-shot=hub-skills-list] [data-card]"); return { nm: cd.querySelector(".nm .t").textContent, pill: cd.querySelector(".ui-status")?.textContent.trim() || "", src: cd.querySelector(".ui-badge.src").textContent, focusMore: document.activeElement === cd.querySelector(".act [data-menu]") }; });
  ok("项目里的技能:标「当前项目」「待允许」,右侧「允许」", JSON.stringify(await firstCard()) === JSON.stringify({ nm: "Photoshop 图层处理", pill: "待允许", src: "当前项目", focusMore: false }), JSON.stringify(await firstCard()));
  await p.click("[data-shot=hub-skills-list] [data-allow]");
  ok("点「允许」后去掉「待允许」,换成 ⋯ 并聚焦", JSON.stringify(await firstCard()) === JSON.stringify({ nm: "Photoshop 图层处理", pill: "", src: "当前项目", focusMore: true }), JSON.stringify(await firstCard()));
  // 技能详情
  const SD = "[data-shot=hub-skill-detail]";
  ok("技能详情页签:指令说明 · 工具与依赖 3 · 附带文件 2", JSON.stringify(await tabsOf(SD)) === JSON.stringify(["指令说明", "工具与依赖 3", "附带文件 2"]), (await tabsOf(SD)).join(" | "));
  await p.click(`${SD} [role=tab][data-panel="tools"]`);
  const sdt = await q((sd) => { const pn = document.querySelector(sd + ' [role=tabpanel][data-panel="tools"]'); return { shown: !pn.hidden, dep: pn.querySelector("[data-dep]").innerText.replace(/\s+/g, " ").trim(), tools: [...pn.querySelectorAll("tr[data-tool]")].map((tr) => tr.querySelector(".nm").childNodes[0].textContent + "|" + tr.querySelector(".ui-risk").innerText.trim() + "|" + tr.querySelector(".ui-rule").innerText.trim()) }; }, SD);
  ok("技能「工具与依赖」:依赖的连接器已连接,两条工具规则", sdt.shown && sdt.dep === "实时行情与财报 已连接" && JSON.stringify(sdt.tools) === JSON.stringify(["查询财务报表|只读|允许", "运行提取脚本|修改|每次询问"]), JSON.stringify(sdt));
  await p.click(`${SD} [role=tab][data-panel="files"]`);
  const sdf = await q((sd) => [...document.querySelectorAll(sd + ' [role=tabpanel][data-panel="files"] [data-file]')].filter((r) => r.getClientRects().length).map((r) => r.querySelector(".t").textContent + "|" + r.querySelector(".val").textContent + "|" + (r.querySelector("button")?.getAttribute("aria-label") || "")), SD);
  ok("技能「附带文件」:两份文件,带大小与预览", JSON.stringify(sdf) === JSON.stringify(["scripts/parse_filing.py|6 KB|预览 parse_filing.py", "references/gaap-metrics.md|12 KB|预览 gaap-metrics.md"]), sdf.join(" ; "));
  await p.click(`${SD} [data-ent-switch]`);
  ok("技能详情开关:关掉后状态胶囊变「已停用」", (await q((sd) => document.querySelector(sd + " [data-ent-pill]").textContent.trim(), SD)) === "已停用");
  await p.click(`${SD} [data-ent-switch]`);
  ok("再打开回到「已启用」", (await q((sd) => document.querySelector(sd + " [data-ent-pill]").textContent.trim(), SD)) === "已启用");
  // 助手详情
  const AD = "[data-shot=hub-agent-detail]";
  ok("助手详情页签:角色设定 · 工具与权限 7 · 预载技能 2", JSON.stringify(await tabsOf(AD)) === JSON.stringify(["角色设定", "工具与权限 7", "预载技能 2"]), (await tabsOf(AD)).join(" | "));
  await p.click(`${AD} [role=tab][data-panel="tools"]`);
  const adt = await q((ad) => { const rules = [...document.querySelectorAll(ad + ' [role=tabpanel][data-panel="tools"] tr[data-tool] .ui-rule')].filter((r) => r.getClientRects().length).map((r) => r.innerText.trim()); const c = {}; rules.forEach((x) => (c[x] = (c[x] || 0) + 1)); return c; }, AD);
  ok("助手「工具与权限」:7 条,允许 4 · 每次询问 1 · 禁止 2", JSON.stringify(adt) === JSON.stringify({ 允许: 4, 禁止: 2, 每次询问: 1 }), JSON.stringify(adt));
  await p.click(`${AD} [role=tab][data-panel="skills"]`);
  const ads = await q((ad) => [...document.querySelectorAll(ad + ' [role=tabpanel][data-panel="skills"] a[data-cap]')].filter((r) => r.getClientRects().length).map((a) => a.querySelector(".t").childNodes[0].textContent + "|" + a.getAttribute("href")), AD);
  ok("助手「预载技能」:财报速读链到技能详情", ads.length === 2 && ads[0] === "财报速读|#hub-skill-detail", ads.join(" ; "));
  const links = await q(() => [...document.querySelectorAll("[data-entity] .ui-entity .meta a")].map((a) => a.textContent + "|" + a.getAttribute("href")));
  ok("技能、助手详情的「来自扩展包」链到扩展包详情", links.length === 2 && links.every((l) => l === "金融投研|#multi-connector-detail"), links.join(" ; "));
  const same = await q(() => ({ pack: document.querySelector('[data-shot=pack-agents] [data-pack="A"] [role=tabpanel][data-panel="agents"] [data-cap] .t').childNodes[0].textContent, card: [...document.querySelectorAll("[data-shot=hub-agents-list] [data-card] .nm .t")].map((t) => t.textContent)[0], detail: document.querySelector("[data-shot=hub-agent-detail] .ui-entity h2").childNodes[0].textContent, packSkill: document.querySelector('[data-shot=pack-skills] [data-pack="A"] [role=tabpanel][data-panel="skills"] [data-cap] .t').childNodes[0].textContent, skillDetail: document.querySelector("[data-shot=hub-skill-detail] .ui-entity h2").childNodes[0].textContent }));
  ok("同一个助手 / 技能在扩展包、频道、详情里同名", same.pack === "投研分析师" && same.card === same.pack && same.detail === same.pack && same.packSkill === "财报速读" && same.skillDetail === same.packSkill, JSON.stringify(same));
  // 密钥框
  await p.click("[data-eye]");
  ok("密钥框:点眼睛显示明文", (await q(() => document.getElementById("news-key").type)) === "text");
  await p.click("[data-eye]");
  ok("密钥框:再点恢复遮挡", (await q(() => document.getElementById("news-key").type)) === "password");
  ok("密钥框背后:PitchBook 待登录、头部 1 / 3", (await q(() => document.querySelector('[data-shot=pack-key] [data-badge]').textContent.replace(/\s+/g, " ").trim())) === "部分就绪1 / 3 个连接器可用");
  // Markdown 预览 / 源码
  await p.click('[data-shot=pv-md] [data-md="source"]');
  const src = await q(() => ({ shown: !document.querySelector('[data-shot=pv-md] [data-md-pane="source"]').hidden, first: document.querySelector('[data-shot=pv-md] .md-src .src .l').textContent }));
  ok("Markdown 切到源码显示原文", src.shown && src.first === "# 季度复盘：价格带与渠道", src.first);
  await p.click('[data-shot=pv-md] [data-md="preview"]');
  // 代码视图:行号不可选、等宽数字、横向可滚
  const code = await q(() => { const g = document.querySelector("[data-shot=pv-code] .gutter"); const sc = document.querySelector("[data-shot=pv-code] .code-scroll"); return { sel: getComputedStyle(g).userSelect, num: getComputedStyle(g).fontVariantNumeric, lines: g.children.length, hx: sc.scrollWidth > sc.clientWidth, vy: sc.scrollHeight > sc.clientHeight }; });
  ok("代码视图:行号不可选且等宽、横纵都能滚", code.sel === "none" && code.num.includes("tabular-nums") && code.hx && code.vy, JSON.stringify(code));
  await p.$eval("[data-shot=pv-code] .code-scroll", (e) => (e.scrollLeft = 200));
  ok("横向滚动时行号停在左侧", await q(() => Math.abs(document.querySelector("[data-shot=pv-code] .gutter").getBoundingClientRect().left - document.querySelector("[data-shot=pv-code] .code-scroll").getBoundingClientRect().left) < 1));
  // 图片菜单都是中文
  const menus = await q(() => [...document.querySelectorAll("[data-shot=pv-image] .ctx [role=menuitem], [data-shot=pv-image-more] [role=menuitem]")].map((b) => b.textContent.trim()));
  ok("图片右键与 ⋯ 菜单全部中文", menus.length >= 15 && menus.every((t) => /[一-鿿]/.test(t) && !/[A-Za-z]{3,}/.test(t)), menus.slice(0, 5).join(" / "));
  // 启动页
  const su = await q(() => { const im = document.querySelector("[data-shot=startup] .mark img"); const r = im.getBoundingClientRect(); return { w: r.width, h: r.height, loaded: im.complete && im.naturalWidth > 0, label: document.querySelector("[data-shot=startup] .lbl").textContent.trim(), failed: document.querySelector("[data-shot=startup-failed] .title").textContent.trim(), btn: document.querySelector("[data-shot=startup-failed] .ui-btn").textContent.trim(), bg: getComputedStyle(document.querySelector("[data-shot=startup] .ui-startup")).backgroundColor, chrome: getComputedStyle(document.querySelector("[data-shot=pack-detail] .fr")).backgroundColor }; });
  ok("启动页:44×44 品牌图、「正在启动工作台…」", su.loaded && su.w === 44 && su.h === 44 && su.label === "正在启动工作台…", `${su.w}×${su.h}`);
  ok("启动页底色与外壳顶栏同色(就绪时不跳变)", su.bg === su.chrome, su.bg);
  ok("未能启动:标题与「重新启动」", su.failed === "本地引擎未能启动" && su.btn === "重新启动");
  // Tab 落点焦点环
  await p.focus(`${D} .ui-entity [data-menu]`);
  let noRing = 0, stops = 0;
  for (let i = 0; i < 30; i++) {
    await p.keyboard.press("Tab");
    const s = await q(() => { const el = document.activeElement; if (!el || el === document.body) return null; const cs = getComputedStyle(el); return cs.boxShadow !== "none" || cs.outlineStyle !== "none"; });
    if (s === null) continue;
    stops++;
    if (!s) noRing++;
  }
  ok("Tab 落点都有焦点环", noRing === 0, `${stops} 个落点,无焦点环 ${noRing}`);
  ok("交互走查无脚本错误、无外部请求", !errors.length && !external.length, [...errors, ...external].slice(0, 3).join(" | "));
  console.log("\n交互走查");
  for (const c of checks) console.log("  " + c);
  await ctx.close();
}

await browser.close();
console.log(fail ? `\n${fail} 项未通过` : "\n全部通过");
process.exit(fail ? 1 : 0);
