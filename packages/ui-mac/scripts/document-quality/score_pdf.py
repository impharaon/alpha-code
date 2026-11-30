"""score_pdf.py <deliverable.pdf> : AC-04's PDF case (plan 切片八「AC-04/05/06/12 实测」), task D.

  1 selectable  the task's verbatim Chinese sentences (content.json W_TITLE and W_BULLETS[0:3]) come back from the PDF's own text
  2 embedded    every font is embedded and carries a ToUnicode map, except the standard 14 (Latin-only, never embedded)
  3 image       at least one raster image object is drawn
  4 header      on every page after the cover, text in the top 12 % of the page
  5 footer      on every page after the cover, text in the bottom 12 % of the page that contains the page number
Prints JSON with each item's status and evidence and `_score`."""
import json, re, sys
from pathlib import Path
import pypdfium2
import pypdfium2.raw as raw
from pypdf import PdfReader

C = json.load(open(Path(__file__).with_name("content.json"), encoding="utf-8"))
CJK = re.compile(r"[㐀-鿿]")
squash = lambda text: re.sub(r"\s+", "", text)


def bands(page):
    width, height = page.get_size()
    text = page.get_textpage()
    top, bottom = [], []
    for index in range(text.count_chars()):
        char = text.get_text_range(index, 1)
        if not char or char.isspace():
            continue
        _, low, _, high = text.get_charbox(index)
        if low >= height * 0.88:
            top.append(char)
        elif high <= height * 0.12:
            bottom.append(char)
    return "".join(top), "".join(bottom)


def cjk_fonts(reader):
    found = {}
    for number, page in enumerate(reader.pages, 1):
        fonts = (page.get("/Resources") or {}).get("/Font") or {}
        for key, ref in fonts.items():
            font = ref.get_object()
            base = str(font.get("/BaseFont"))
            descendants = font.get("/DescendantFonts")
            descriptor = (descendants[0].get_object() if descendants else font).get("/FontDescriptor")
            descriptor = descriptor.get_object() if descriptor else {}
            embedded = any(name in descriptor for name in ("/FontFile", "/FontFile2", "/FontFile3"))
            found.setdefault(base, {"subtype": str(font.get("/Subtype")), "embedded": embedded, "toUnicode": "/ToUnicode" in font, "pages": []})["pages"].append(number)
    return found


def main(path):
    pdf = pypdfium2.PdfDocument(path)
    text = squash("".join(page.get_textpage().get_text_range() for page in pdf))
    wanted = [C["W_TITLE"], *C["W_BULLETS"][:3]]
    present = {sentence: squash(sentence) in text for sentence in wanted}
    result = {"_pages": len(pdf), "_cjkChars": len(CJK.findall(text))}
    result["1_selectable"] = {"status": "pass" if all(present.values()) and result["_cjkChars"] >= 200 else "fail", "sentences": present}
    fonts = cjk_fonts(PdfReader(path))
    standard = re.compile(r"^/(Courier|Helvetica|Times|Symbol|ZapfDingbats)")
    own = {name: value for name, value in fonts.items() if not standard.match(name)}
    result["2_embedded"] = {"status": "pass" if own and all(v["embedded"] and v["toUnicode"] for v in own.values()) else "fail", "fonts": fonts}
    images = []
    for number, page in enumerate(pdf, 1):
        for item in page.get_objects(filter=[raw.FPDF_PAGEOBJ_IMAGE], max_depth=4):
            left, bottom, right, top = item.get_bounds()
            images.append({"page": number, "widthPt": round(right - left), "heightPt": round(top - bottom)})
    result["3_image"] = {"status": "pass" if images else "fail", "images": images}
    pages = []
    for number, page in enumerate(pdf, 1):
        head, foot = bands(page)
        pages.append({"page": number, "header": head[:40], "footer": foot[:40], "footerHasNumber": str(number) in re.findall(r"\d+", foot)})
    later = pages[1:] or pages
    result["4_header"] = {"status": "pass" if all(p["header"] for p in later) else "fail", "pages": pages}
    result["5_footer"] = {"status": "pass" if all(p["footer"] and p["footerHasNumber"] for p in later) else "fail"}
    result["_score"] = sum(1 for key, value in result.items() if not key.startswith("_") and value["status"] == "pass")
    print(json.dumps(result, ensure_ascii=False, indent=1))


if __name__ == "__main__":
    main(sys.argv[1])
