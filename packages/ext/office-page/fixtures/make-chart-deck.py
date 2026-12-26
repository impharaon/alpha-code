#!/usr/bin/env python3
"""#1964 / #1977 —— 浏览器端到端夹具:一份带柱图、折线图和项目符号的真 PPTX。

    python3 make-chart-deck.py     # 就地重写 chart-deck.pptx.b64(需要 python-pptx)

三样东西各对应一个缺陷:
  · 柱图、折线图:图表加载器没注册时整块空白(#1964);
  · 第二页的项目符号写成 XML 字符引用 `char="&#x2022;"`(PowerPoint 与其他生成器都会这样写),
    worker 没解码时显示成 `&`(#1977)。lxml 默认把「•」原样写成 UTF-8,所以装箱后把这一处属性
    改写成字符引用 —— 这是 XML infoset 等价改写,内容不变。
以 base64 落盘,理由同 renderers/fixtures/office-containers/make-containers.py(仓里的 NUL 字节闸)。
"""
import base64, io, os, zipfile
from pptx import Presentation
from pptx.chart.data import CategoryChartData
from pptx.enum.chart import XL_CHART_TYPE
from pptx.util import Inches

HERE = os.path.dirname(os.path.abspath(__file__))

deck = Presentation()
data = CategoryChartData()
data.categories = ["Q1", "Q2", "Q3", "Q4"]
data.add_series("Revenue", (12, 18, 9, 21))
data.add_series("Cost", (7, 8, 6, 11))

columns = deck.slides.add_slide(deck.slide_layouts[5])
columns.shapes.title.text = "Columns"
columns.shapes.add_chart(XL_CHART_TYPE.COLUMN_CLUSTERED, Inches(1), Inches(1.5), Inches(8), Inches(5), data)

bullets = deck.slides.add_slide(deck.slide_layouts[1])
bullets.shapes.title.text = "Bullets"
body = bullets.placeholders[1].text_frame
body.text = "BULLET-ONE"
pPr = body.paragraphs[0]._p.get_or_add_pPr()
font = pPr.makeelement("{http://schemas.openxmlformats.org/drawingml/2006/main}buFont", {"typeface": "Arial"})
char = pPr.makeelement("{http://schemas.openxmlformats.org/drawingml/2006/main}buChar", {"char": "•"})
pPr.append(font)
pPr.append(char)

lines = deck.slides.add_slide(deck.slide_layouts[5])
lines.shapes.title.text = "Lines"
lines.shapes.add_chart(XL_CHART_TYPE.LINE_MARKERS, Inches(1), Inches(1.5), Inches(8), Inches(5), data)

raw = io.BytesIO()
deck.save(raw)
out = io.BytesIO()
with zipfile.ZipFile(raw) as src, zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as dst:
    for info in src.infolist():
        data_bytes = src.read(info.filename)
        if info.filename == "ppt/slides/slide2.xml":
            before = data_bytes
            data_bytes = data_bytes.replace('char="•"'.encode(), b'char="&#x2022;"')
            assert data_bytes != before, "bullet attribute not found"
        dst.writestr(info, data_bytes)

with open(os.path.join(HERE, "chart-deck.pptx.b64"), "w") as f:
    f.write(base64.encodebytes(out.getvalue()).decode())
