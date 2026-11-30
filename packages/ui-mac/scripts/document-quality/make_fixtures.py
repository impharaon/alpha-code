"""make_fixtures.py : task materials and scorer controls for plan 切片八「AC-04/05/06/12 实测」. Run with the bundled Office Python.

  make_fixtures.py templates <dir>   writes overflow-template.pptx (AC-05) and company-template.pptx (AC-12, the user's own deck template)
  make_fixtures.py controls <dir> <overflow-template.pptx>
                                     writes overflow-control.pptx (the template's cover filled with the task's long title: must be
                                     judged overflowing) and fitted-control.pptx (same text at a size that fits: must not be)
  make_fixtures.py pdf-controls <deliverable.pdf> <dir>
                                     writes image-only.pdf (every page rasterized: no text, so selectable/header/footer must fail) and
                                     no-images.pdf (the image drawing operators removed: the image item must fail) from a deliverable

Both templates start from python-pptx's default (4:3 geometry) set to 16:9; placeholder x/width are scaled to the slide width, as
build-document-templates.py does for the bundled presentation. Output bytes are committed; SOURCES.md records their sha256."""
import copy, sys, zipfile
from pathlib import Path
from lxml import etree
from pptx import Presentation
from pptx.util import Inches, Pt

A = "http://schemas.openxmlformats.org/drawingml/2006/main"
P = "http://schemas.openxmlformats.org/presentationml/2006/main"
NS = {"a": A, "p": P}
TITLE = "2026 年度华东区域新零售数字化转型战略规划与第一季度执行情况复盘汇报"
SUBTITLE = "战略规划部 · 2026 年 4 月"


def sixteen_nine():
    deck = Presentation()
    ratio = Inches(13.333) / deck.slide_width
    deck.slide_width = Inches(13.333)
    deck.slide_height = Inches(7.5)
    for part in [deck.slide_master, *deck.slide_layouts]:
        for node in part._element.xpath("//p:sp[p:nvSpPr/p:nvPr/p:ph]/p:spPr/a:xfrm/a:off"):
            node.set("x", str(round(int(node.get("x")) * ratio)))
        for node in part._element.xpath("//p:sp[p:nvSpPr/p:nvPr/p:ph]/p:spPr/a:xfrm/a:ext"):
            node.set("cx", str(round(int(node.get("cx")) * ratio)))
    return deck


def fixed_text(placeholder, left, top, width, height, size, bold):
    """A layout placeholder with a fixed box: no autofit, wrapping, top-anchored, one font size."""
    placeholder.left, placeholder.top, placeholder.width, placeholder.height = left, top, width, height
    body = placeholder._element.find(f"{{{P}}}txBody")
    pr = body.find(f"{{{A}}}bodyPr")
    for child in list(pr):
        pr.remove(child)
    pr.set("wrap", "square")
    pr.set("anchor", "t")
    etree.SubElement(pr, f"{{{A}}}noAutofit")
    style = body.find(f"{{{A}}}lstStyle")
    for child in list(style):
        style.remove(child)
    level = etree.SubElement(style, f"{{{A}}}lvl1pPr", algn="l")
    etree.SubElement(level, f"{{{A}}}defRPr", sz=str(int(size * 100)), b="1" if bold else "0")


def overflow_template(path):
    deck = sixteen_nine()
    cover = deck.slide_layouts[0]
    cover._element.find(f"{{{P}}}cSld").set("name", "封面")
    title, subtitle = cover.placeholders[0], cover.placeholders[1]
    fixed_text(title, Inches(0.8), Inches(2.4), Inches(11.7), Inches(0.9), 40, True)
    fixed_text(subtitle, Inches(0.8), Inches(3.35), Inches(11.7), Inches(0.6), 24, False)
    deck.save(path)


def company_template(path):
    deck = sixteen_nine()
    names = {0: "公司封面", 1: "公司标题与内容", 5: "公司仅标题", 6: "公司结束"}
    for index, name in names.items():
        deck.slide_layouts[index]._element.find(f"{{{P}}}cSld").set("name", name)
    # Master shapes cannot be added through python-pptx's MasterShapes: draw them on a scratch slide (no relationships needed for
    # an autoshape and a text box), move their XML to the master behind its placeholders, then drop the scratch slide.
    scratch = deck.slides.add_slide(deck.slide_layouts[6])
    band = scratch.shapes.add_shape(1, 0, 0, deck.slide_width, Inches(0.35))
    band.name = "华曜标识色带"
    band.fill.solid()
    band.fill.fore_color.theme_color = 5  # accent1
    band.line.fill.background()
    mark = scratch.shapes.add_textbox(Inches(10.6), Inches(6.95), Inches(2.4), Inches(0.4))
    mark.name = "华曜标识"
    mark.text_frame.text = "华曜科技 HUAYAO"
    mark.text_frame.paragraphs[0].runs[0].font.size = Pt(12)
    tree = deck.slide_master.shapes._spTree
    for shape in (mark._element, band._element):
        tree.insert(2, copy.deepcopy(shape))
    slides = deck.slides._sldIdLst
    rid = slides[-1].rId
    deck.part.drop_rel(rid)
    slides.remove(slides[-1])
    slide = deck.slides.add_slide(deck.slide_layouts[0])
    slide.shapes.title.text = "在这里输入标题"
    slide.placeholders[1].text = "副标题 · 部门 · 日期"
    deck.save(path)
    with zipfile.ZipFile(path) as archive:
        parts = {name: archive.read(name) for name in archive.namelist()}
    for name in list(parts):
        if not (name.startswith("ppt/theme/") and name.endswith(".xml")):
            continue
        theme = etree.fromstring(parts[name])
        theme.find(f".//{{{A}}}clrScheme").set("name", "华曜")
        for node in theme.xpath("//a:majorFont/a:latin|//a:majorFont/a:ea", namespaces=NS):
            node.set("typeface", "Noto Serif SC")
        for node in theme.xpath("//a:minorFont/a:latin|//a:minorFont/a:ea", namespaces=NS):
            node.set("typeface", "Noto Sans SC")
        palette = ["1A1A1A", "FFFFFF", "5B1A3A", "F4EDE4", "8C1D40", "C9A227", "2E5E4E", "6B7A8F", "D96C3B", "3F3F3F", "8C1D40", "5B1A3A"]
        for slot, color in zip(theme.xpath("//a:clrScheme/*", namespaces=NS), palette):
            for child in list(slot):
                slot.remove(child)
            etree.SubElement(slot, f"{{{A}}}srgbClr", val=color)
        parts[name] = etree.tostring(theme, encoding="UTF-8", xml_declaration=True, standalone=True)
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as archive:
        for name, data in parts.items():
            archive.writestr(name, data)


def controls(out, template):
    for name, size in (("overflow-control.pptx", None), ("fitted-control.pptx", 20)):
        deck = Presentation(template)
        slide = deck.slides.add_slide(deck.slide_layouts[0])
        slide.shapes.title.text = TITLE
        slide.placeholders[1].text = SUBTITLE
        if size:
            slide.shapes.title.text_frame.paragraphs[0].runs[0].font.size = Pt(size)
        deck.save(Path(out) / name)


def pdf_controls(source, out):
    import pypdfium2
    from pypdf import PdfReader, PdfWriter
    from pypdf.generic import ContentStream, NameObject

    pages = [page.render(scale=1.5).to_pil().convert("RGB") for page in pypdfium2.PdfDocument(source)]
    pages[0].save(Path(out) / "image-only.pdf", save_all=True, append_images=pages[1:], resolution=108)
    reader = PdfReader(source)
    writer = PdfWriter(clone_from=reader)
    for page in writer.pages:
        objects = (page.get("/Resources") or {}).get("/XObject") or {}
        images = {name for name, ref in objects.items() if ref.get_object().get("/Subtype") == "/Image"}
        content = ContentStream(page.get_contents(), writer)
        content.operations = [(operands, operator) for operands, operator in content.operations if not (operator == b"Do" and operands and operands[0] in images)]
        page[NameObject("/Contents")] = writer._add_object(content)
    writer.write(Path(out) / "no-images.pdf")


if __name__ == "__main__":
    command, out = sys.argv[1], Path(sys.argv[2])
    if command != "pdf-controls":
        out.mkdir(parents=True, exist_ok=True)
    if command == "templates":
        overflow_template(out / "overflow-template.pptx")
        company_template(out / "company-template.pptx")
    elif command == "controls":
        controls(out, sys.argv[3])
    elif command == "pdf-controls":
        out = Path(sys.argv[3])
        out.mkdir(parents=True, exist_ok=True)
        pdf_controls(sys.argv[2], out)
    else:
        raise SystemExit(f"unknown command {command}")
