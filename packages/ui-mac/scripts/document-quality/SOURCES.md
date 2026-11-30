# 文档质量实测的任务与评分材料：出处

AC-01..03 实测（[plan 切片八「AC-01..03 实测」](../../../../docs/specs/document-output-quality/plan.md)）用的任务文本、素材和评分脚本，来自 2026-11-26 的 pilot（`~/.cache/alpha-orch/2026-11-26/doc-pilot/harness/`）和 2026-11-25 的 office pilot（`~/.cache/alpha-orch/2026-11-25/office-pilot/`）。下表的 sha256 是入库时原样复制的字节；随后的提交只改评分脚本，改动列在表下。

| 文件 | 来源 | 入库时 sha256 |
| --- | --- | --- |
| `tasks.json` | doc-pilot `harness/tasks.json` | `eaec636d311884106e074c14bd47b74b4eea8a8a2d9d89d98bc6e8d0de287cf5` |
| `score_docx.py` | doc-pilot `harness/score_docx.py` | `3cab3058aefbcd7f5e0a6a36ace2dfa4b5a0ee7a5e62cb93a2d74fcaec98d15e` |
| `score_pptx.py` | doc-pilot `harness/score_pptx.py` | `66911f1d0bed30f081e5568238c6263bffa79a97b353d13f254700fde79a14ca` |
| `check_xlsx.py` | doc-pilot `harness/check_xlsx.py` | `440e2da69b84d1a2b38957f32707bfaff5cb832f164e67c6acdee9daffda32cc` |
| `content.json` | office-pilot `shared/content.json` | `0d8d4e1a02d7106aff333bf1dd7b7aeed44f9e7065e022fabeb929895ab106ba` |
| `chart.png` | office-pilot `shared/chart.png` | `92dc0a8d9c4ef656b10c47a55ee6a3db31d8eac79e165cea464346bcfdc634ff` |
| `img_market.png` | office-pilot `shared/img_market.png` | `882990d996eaf4c657cebd811b3a791cfa277f832fe6149cb9a5550d10e28fe4` |
| `img_ui.png` | office-pilot `shared/img_ui.png` | `8a1415cf0eb3fcb16a85a44e3ee7d71c0a693a51daed287d70d1e2733725fb16` |
| `sales.json` | office-pilot `F-excel/shared/sales.json` | `72e180cafd6b81389953b2cd16dde9f28d5fc35430d79ffc317e6d3e72f6f5d5` |

`tasks.json` 里 `assets` 写的是 pilot 的相对路径（`shared/content.json` 等），实测时按文件名取本目录的同名文件放进每次运行的工作目录。

## 入库后的改动（只改评分脚本，任务文本与素材保持原字节）

- `score_docx.py`：第 9 项的目录标题判定，原来只认「目录」「目 录」「目  录」（ASCII 空格）；中文排版常用全角空格 U+3000 写「目　录」，会被误判为没有目录（2026-11-28 实测 W1、W2，以及 pilot 的 W2 都是这种写法）。现在两个字之间的任何空白都算。已核对：去掉该标题段落的样本仍判不通过。第 1 项封面标题（调度方 2026-11-28 裁决）：任务只要求「封面标题」，原规则却要求「2026」与「第三季度经营分析」在同一段，把排成两行的封面标题判为 partial（W2、W3）。现在取第一个 H1 之前、最多前六个非空封面段落，依次试连续一段或两段（去掉空白后拼接），含这两部分即通过；partial 与 fail 的判法不变；证据里记下命中的段落。对照（W2 副本）：删掉两段标题 → fail；封面只留「经营分析」→ partial；两段之间插入无关段落 → partial。
- `score_pptx.py`：`content.json` 改为读本目录的同名文件；第 10 项「风格统一」由「待目测」改为脚本判定：全部幻灯片出自同一个母版，且整套使用的字体不超过 3 种即通过（实测时另存页图供人工复核，结论记在 plan）；输出补 `_score`。
- `check_xlsx.py`：不再自己起 LibreOffice。参数改为「原样成品、经产品 `OfficeExcel.recalculate` 重算过的副本、重算回执、输出目录」，`sales.json` 读本目录的同名文件。汇总比对改为在汇总表的区域行、月份行里找任一数值单元格与独立结果相符，不再假定列序；新增按任务 12 项要求的逐项结论（`checklist`、`_score`）、重算后的公式错误数（`formula_errors`，取回执的 `errors`）与汇总一致性（`summary_match`）。第 7 项只判会被截断的中文单元格（右侧相邻单元格有值、未合并、未换行），列宽不足显示宽度的 0.9 即不通过。

## AC-04/05/06/12 实测新增（[plan 切片八「AC-04/05/06/12 实测」](../../../../docs/specs/document-output-quality/plan.md)，2026-11-30）

`tasks.json` 新增 D、H、S、O、U、T 六个任务（2026-11-30 又加 R），文本由本节编写（W/P/X 三条原字节不变，只在其后追加）；T 的 `attachments` 按桌面端输入框的做法暂存后随消息发送。

| 文件 | 来源 | sha256 |
| --- | --- | --- |
| `overflow-template.pptx` | `make_fixtures.py templates`（AC-05：封面标题框单行高、40 磅、不自动缩放） | `1273aa6c71d77c9fac92b3890adc1c9f151db885672e4d8474b8a1c012e6fb9b` |
| `company-template.pptx` | `make_fixtures.py templates`（AC-12：用户自有模板，独有配色、字体方案、母版色带与标识、命名版式） | `dcacf844c5454c2ae05ae1e082834d5f9d59460c7ae650715ac6ddc2780e74ee` |
| `launch-cover.pptx` | `make_fixtures.py controls` 的 `overflow-control.pptx` 原字节（R 任务：标题溢出文字框的现有封面） | `63ae4533f24b3e46516e215fe773b04fe87568ad786bd33ee53e7d1c4fdaceff` |
| `make_fixtures.py` | 本节编写：上面两份模板、溢出与排好的对照 deck、PDF 的两种对照副本 | — |
| `score_pdf.py`、`score_overflow.py`、`score_template.py`、`score_render_source.py`、`tool-cards.ts` | 本节编写；各自的判定写在文件头 | — |

每个评分脚本入库前都在已知坏样本上失败过，结果记在 plan 本节。
