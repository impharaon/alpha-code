// 评审稿渲染自检:Chromium 无头渲染 frame.html,浅色 / 深色 × 1440×900 / 1280×800;检查锚点、横向溢出、裁切、图标引用、对比度与键盘可达。
// 用法:node docs/design/2026-12-15-account-popover-classic/verify-render.mjs [截图目录]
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

const ANCHORS = ["compare-before-after", "account-popover-classic", "states-matrix", "state-pro", "state-signed-out", "relation-and-links"];
const SIZES = [{ w: 1440, h: 900 }, { w: 1280, h: 800 }];
const THEMES = ["light", "dark"];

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

function audit(anchors) {
  const out = { overflowX: 0, frames: 0, missingAnchors: [], brokenLinks: [], missingIcons: [], clippedText: [], a11y: [], upstreamName: [], lowContrast: [] };
  const de = document.documentElement;
  out.overflowX = Math.max(0, de.scrollWidth - de.clientWidth);
  out.frames = document.querySelectorAll(".dz-frame").length;
  for (const id of anchors) {
    if (!document.getElementById(id)) out.missingAnchors.push(id);
  }
  document.querySelectorAll('a[href^="#"]').forEach((a) => {
    const id = a.getAttribute("href").slice(1);
    if (id && !document.getElementById(id)) out.brokenLinks.push(id);
  });
  document.querySelectorAll("use").forEach((u) => {
    const h = u.getAttribute("href");
    if (!document.querySelector(h)) out.missingIcons.push(h);
  });

  const visible = (el) => {
    const s = getComputedStyle(el);
    return s.display !== "none" && s.visibility !== "hidden" && el.getClientRects().length > 0 && !el.closest("[hidden]");
  };
  const clipAncestor = (el) => {
    for (let p = el.parentElement; p; p = p.parentElement) {
      const s = getComputedStyle(p);
      if (s.overflowX !== "visible" || s.overflow === "hidden") return p;
    }
    return null;
  };
  const label = (el) => (el.id ? "#" + el.id : el.tagName.toLowerCase()) + " «" + (el.textContent || el.getAttribute("aria-label") || "").trim().slice(0, 24) + "»";

  const textEls = [...document.querySelectorAll("body *")].filter((el) => visible(el) && [...el.childNodes].some((n) => n.nodeType === 3 && n.textContent.trim()));
  for (const el of textEls) {
    if (el.closest(".ellipsis, .grow, svg")) continue;
    const st = getComputedStyle(el);
    if (st.textOverflow === "ellipsis") continue;
    const r = el.getBoundingClientRect();
    const c = clipAncestor(el);
    if (!c) continue;
    const cr = c.getBoundingClientRect();
    if (r.right > cr.right + 1.5 && r.left < cr.right) out.clippedText.push(label(el) + ` (+${Math.round(r.right - cr.right)}px)`);
  }

  const named = (el) => (el.getAttribute("aria-label") || el.getAttribute("aria-labelledby") || el.textContent.trim() || "").trim().length > 0;
  document.querySelectorAll("button, a[href], [role=button], [role=menuitem]").forEach((el) => {
    if (!visible(el) || el.closest(".fx-bar")) return;
    if (!named(el)) out.a11y.push("无名 " + label(el));
    if (el.hasAttribute("aria-haspopup") && !el.hasAttribute("aria-expanded")) out.a11y.push("缺 aria-expanded " + label(el));
  });

  document.querySelectorAll(".dz-frame").forEach((f) => {
    const t = f.innerText || "";
    const m = t.match(/opencode|\.config\/opencode/i);
    if (m) out.upstreamName.push(m[0]);
  });

  const parse = (c) => { const m = c.match(/rgba?\(([^)]+)\)/); if (!m) return null; const p = m[1].split(/[ ,/]+/).filter(Boolean).map(Number); return { r: p[0], g: p[1], b: p[2], a: p.length > 3 ? p[3] : 1 }; };
  const lum = (c) => { const f = (v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4); }; return 0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b); };
  const blend = (top, bot) => ({ r: top.r * top.a + bot.r * (1 - top.a), g: top.g * top.a + bot.g * (1 - top.a), b: top.b * top.a + bot.b * (1 - top.a), a: 1 });
  const bgOf = (el) => {
    const stack = [];
    for (let p = el; p; p = p.parentElement) {
      const s = getComputedStyle(p);
      const c = parse(s.backgroundColor);
      if (c && c.a > 0) { stack.push(c); if (c.a >= 1) break; }
      if (s.backgroundImage && s.backgroundImage !== "none") return null;
    }
    let base = document.documentElement.dataset.colorScheme === "dark" ? { r: 11, g: 11, b: 13, a: 1 } : { r: 255, g: 255, b: 255, a: 1 };
    for (let i = stack.length - 1; i >= 0; i--) base = blend(stack[i], base);
    return base;
  };
  for (const el of textEls) {
    if (el.closest("svg, [disabled], [aria-disabled=true]")) continue;
    const s = getComputedStyle(el);
    if (parseFloat(s.opacity) < 1) continue;
    const fg = parse(s.color); const bg = bgOf(el);
    if (!fg || !bg) continue;
    const f = fg.a < 1 ? blend(fg, bg) : fg;
    const L1 = lum(f), L2 = lum(bg);
    const ratio = (Math.max(L1, L2) + 0.05) / (Math.min(L1, L2) + 0.05);
    const big = parseFloat(s.fontSize) >= 18.66 || (parseFloat(s.fontSize) >= 14 && +s.fontWeight >= 700);
    if (ratio < (big ? 3 : 4.5)) out.lowContrast.push(`${label(el)} ${ratio.toFixed(2)}:1`);
  }
  return out;
}

let browser;
try { browser = await chromium.launch(); } catch { browser = await chromium.launch({ executablePath: findChromium() }); }

let fail = 0;
for (const theme of THEMES) {
  for (const { w, h } of SIZES) {
    const ctx = await browser.newContext({ viewport: { width: w, height: h }, deviceScaleFactor: 2 });
    const external = [];
    await ctx.route("**/*", (route) => {
      const u = route.request().url();
      if (u.startsWith("file:") || u.startsWith("data:") || u.startsWith("blob:")) return route.continue();
      external.push(u);
      return route.abort();
    });
    const p = await ctx.newPage();
    const errors = [];
    p.on("pageerror", (e) => errors.push(String(e)));
    p.on("console", (m) => m.type() === "error" && errors.push(m.text()));
    await p.goto(pathToFileURL(path.join(here, "frame.html")).href + `?theme=${theme}`);
    await p.waitForFunction(() => document.documentElement.dataset.ready === "1");
    await p.waitForTimeout(150);
    await p.addStyleTag({ content: ".fx-bar { position: static !important; }" });

    const r = await p.evaluate(audit, ANCHORS);
    if (shotDir && w === 1440) {
      for (const s of await p.$$("[data-shot]")) {
        const id = await s.evaluate((el) => el.dataset.shot);
        await s.scrollIntoViewIfNeeded();
        await s.screenshot({ path: path.join(shotDir, `${theme}-${id}.png`) });
      }
    }

    const keys = ["missingAnchors", "brokenLinks", "missingIcons", "clippedText", "a11y", "upstreamName", "lowContrast"];
    const bad = r.overflowX > 0 || keys.some((k) => r[k].length > 0) || errors.length > 0 || external.length > 0;
    if (bad) fail++;
    console.log(`${bad ? "✗" : "✓"} ${theme} ${w}×${h} · 画框 ${r.frames} · 横向溢出 ${r.overflowX}px · 缺图标 ${r.missingIcons.length} · 文字裁切 ${r.clippedText.length} · 低对比 ${r.lowContrast.length} · a11y ${r.a11y.length} · 外部请求 ${external.length} · 错误 ${errors.length}`);
    for (const k of keys) for (const item of r[k]) console.log(`  ${k}: ${item}`);
    for (const u of external) console.log(`  external: ${u}`);
    for (const e of errors) console.log(`  error: ${e}`);
    await ctx.close();
  }
}

// 交互自检：外观三段胶囊切换 + 版本复制
{
  const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  const p = await ctx.newPage();
  await p.goto(pathToFileURL(path.join(here, "frame.html")).href);
  await p.waitForFunction(() => document.documentElement.dataset.ready === "1");
  await p.click('#account-popover-classic [data-scheme="dark"]');
  const darkPressed = await p.getAttribute('#account-popover-classic [data-scheme="dark"]', "aria-pressed");
  const sysPressed = await p.getAttribute('#account-popover-classic [data-scheme="system"]', "aria-pressed");
  if (darkPressed !== "true" || sysPressed !== "false") { fail++; console.log("✗ 外观三段胶囊切换未生效"); }
  else console.log("✓ 外观三段胶囊单行切换生效");

  await p.click("#account-popover-classic [data-copy-ver]");
  const verText = await p.textContent("#account-popover-classic [data-copy-ver]");
  if (!verText.includes("已复制")) { fail++; console.log("✗ 版本号点击复制反馈未生效"); }
  else console.log("✓ 版本号点击复制反馈生效");
  await ctx.close();
}

await browser.close();
process.exit(fail ? 1 : 0);
