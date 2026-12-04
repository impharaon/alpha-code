# 中文排版整理:只改 HTML 文本节点(跳过 script / style / pre / code 与属性值)。
# 1) 与中文相邻的半角 , ; : ? ! ( ) 改全角;2) 中文与拉丁字母 / 数字之间补一个空格;3) 全角标点两侧不留空格。
# 用法:python3 typeset-zh.py gallery.html frames.html [--check]
import re
import sys

CJK = "一-鿿"
CJKP = "一-鿿　-〿＀-￯"
FW = {",": "，", ";": "；", ":": "：", "?": "？", "!": "！", "(": "（", ")": "）"}
SKIP = ("script", "style", "pre", "code")


def fix_text(t):
    out = []
    n = len(t)
    for i, ch in enumerate(t):
        if ch in FW:
            prev = t[i - 1] if i > 0 else " "
            nxt = t[i + 1] if i + 1 < n else " "
            if re.match("[" + CJKP + "]", prev) or re.match("[" + CJKP + "]", nxt):
                out.append(FW[ch])
                continue
        out.append(ch)
    t = "".join(out)
    t = re.sub("([" + CJK + "])([A-Za-z0-9¥])", r"\1 \2", t)
    t = re.sub("([A-Za-z0-9%])([" + CJK + "])", r"\1 \2", t)
    t = re.sub(" ?([，；：？！（）。、]) ?", r"\1", t)
    return t


def run(path, check):
    s = open(path, encoding="utf-8").read()
    parts = re.split(r"(<[^>]+>)", s)
    depth = 0
    changed = []
    for k, p in enumerate(parts):
        if p.startswith("<"):
            m = re.match(r"</?([a-zA-Z0-9]+)", p)
            if m and m.group(1).lower() in SKIP:
                if p.startswith("</"):
                    depth = max(0, depth - 1)
                elif not p.endswith("/>"):
                    depth += 1
            continue
        if depth or not p.strip():
            continue
        new = fix_text(p)
        if new != p:
            changed.append((p.strip()[:40], new.strip()[:40]))
            parts[k] = new
    if not check:
        open(path, "w", encoding="utf-8").write("".join(parts))
    print(path, "改动的文本节点:", len(changed))
    for a, b in changed[:12]:
        print("   ", a, "→", b)
    return len(changed)


if __name__ == "__main__":
    check = "--check" in sys.argv
    total = sum(run(f, check) for f in sys.argv[1:] if not f.startswith("--"))
    sys.exit(1 if check and total else 0)
