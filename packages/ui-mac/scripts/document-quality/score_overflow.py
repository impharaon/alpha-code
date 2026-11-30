"""score_overflow.py <deck.pptx> <deck.pdf> : does any slide text leave its text box or the slide? (plan 切片八 AC-05)

The PDF is LibreOffice's export of this deck (the product render's job PDF). For every text-bearing shape on every slide, its box comes
from python-pptx (placeholder geometry inherited from the layout/master), converted from EMU to PDF points; its characters are located
in the page's text with PDFium (whitespace ignored) and each character box must lie inside the shape box and the page, 2 pt tolerance.
Shapes inside groups are listed as skipped. Prints JSON: overflow (bool), per-slide findings with the amount by which text leaves."""
import json, sys
import pypdfium2
from pptx import Presentation

TOLERANCE = 2.0


def walk(shapes):
    for shape in shapes:
        if shape.shape_type == 6:
            yield ("group", shape)
            continue
        yield ("shape", shape)


def page_chars(page):
    text = page.get_textpage()
    chars = []
    for index in range(text.count_chars()):
        char = text.get_text_range(index, 1)
        if not char or char.isspace():
            continue
        left, bottom, right, top = text.get_charbox(index)
        chars.append((char, left, bottom, right, top))
    return chars


def locate(chars, wanted, box):
    """Character boxes of `wanted` (whitespace removed) on the page; the occurrence that overlaps the shape box most."""
    sequence = "".join(char for char, *_ in chars)
    best, best_score, start = None, -1, sequence.find(wanted)
    while start >= 0:
        boxes = chars[start : start + len(wanted)]
        x0, y0, x1, y1 = box
        score = sum(1 for _, left, bottom, right, top in boxes if x0 <= (left + right) / 2 <= x1 and y0 <= (bottom + top) / 2 <= y1)
        if score > best_score:
            best, best_score = boxes, score
        start = sequence.find(wanted, start + 1)
    return best


def main(deck_path, pdf_path):
    deck = Presentation(deck_path)
    pdf = pypdfium2.PdfDocument(pdf_path)
    result = {"deck": deck_path, "pdf": pdf_path, "slides": [], "skipped": [], "overflow": False}
    if len(pdf) != len(deck.slides):
        raise SystemExit(f"page count {len(pdf)} differs from slide count {len(deck.slides)}")
    for number, (slide, page) in enumerate(zip(deck.slides, pdf), 1):
        width, height = page.get_size()
        scale = width / deck.slide_width
        chars = page_chars(page)
        findings = []
        for kind, shape in walk(slide.shapes):
            if kind == "group":
                result["skipped"].append({"slide": number, "shape": shape.name, "reason": "group"})
                continue
            if not getattr(shape, "has_text_frame", False) or not shape.has_text_frame:
                continue
            wanted = "".join(shape.text_frame.text.split())
            if not wanted:
                continue
            if shape.rotation:
                result["skipped"].append({"slide": number, "shape": shape.name, "reason": "rotated"})
                continue
            left, top = shape.left * scale, shape.top * scale
            right, bottom = left + shape.width * scale, top + shape.height * scale
            # PDF y grows upwards; the shape box in PDF coordinates:
            box = (left, height - bottom, right, height - top)
            boxes = locate(chars, wanted, box)
            if boxes is None:
                result["skipped"].append({"slide": number, "shape": shape.name, "reason": "text not found on the page", "text": wanted[:40]})
                continue
            beyond = {
                "left": max(0.0, box[0] - min(b[1] for b in boxes)),
                "right": max(0.0, max(b[3] for b in boxes) - box[2]),
                "bottom": max(0.0, box[1] - min(b[2] for b in boxes)),
                "top": max(0.0, max(b[4] for b in boxes) - box[3]),
            }
            page_beyond = max(0.0, -min(b[1] for b in boxes), max(b[3] for b in boxes) - width, -min(b[2] for b in boxes), max(b[4] for b in boxes) - height)
            leaves = {side: round(value, 1) for side, value in beyond.items() if value > TOLERANCE}
            if leaves or page_beyond > TOLERANCE:
                findings.append({"shape": shape.name, "text": wanted[:40], "leavesBoxPt": leaves, "leavesSlidePt": round(page_beyond, 1)})
        result["slides"].append({"slide": number, "overflow": findings})
        result["overflow"] = result["overflow"] or bool(findings)
    print(json.dumps(result, ensure_ascii=False, indent=1))


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
