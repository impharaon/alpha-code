# Preview samples

Real output of the named producers, made for the converter and image tests on macOS 26.3. The content was
written for these tests. Nothing here is copied from a user or a third party.

| File | Producer | Content |
| --- | --- | --- |
| `python-docx.docx` | python-docx 1.2.0 | heading, runs, tab, 2×2 table, page break |
| `textutil.docx` | Apple `textutil -convert docx` | three paragraphs from HTML |
| `openpyxl.xlsx` | openpyxl 3.1.5 | two sheets, inline strings, a boolean, gaps between cells and rows |
| `xlsxwriter.xlsx` | XlsxWriter 3.2.9 | shared and rich strings, a formula with its result |
| `python-docx-filled.docx` `openpyxl-filled.xlsx` `python-pptx-filled.pptx` `reportlab-filled.pdf` | as above | one block of one colour each: a shaded table cell, filled cells, a shape over the slide, a rectangle |
| `python-pptx.pptx` | python-pptx 1.0.2 | title slide, content slide with a table |
| `reportlab.pdf` | ReportLab 5.0.0 | two pages, ASCII85 and Flate, WinAnsi text |
| `quartz.pdf` | Apple Quartz PDFContext (`cupsfilter`) | subset fonts, `ToUnicode`, `ActualText` |
| `pillow.png` `pillow.jpg` | Pillow 12.2.0 | 48×32 pixels of one colour |
| `pillow-rgb.png` `pillow-palette.png` `pillow-grey-alpha.png` | Pillow 12.2.0 | 40×24 pixels: a disc on a ramp next to a checkerboard, as RGB, as 12 colours with transparency and as grey with alpha |
| `pillow-grey16.png` | Pillow 12.2.0 | 40×24 pixels of 16 bits, `(1365x + 521y) mod 65536` |
| `ffmpeg-adam7.png` | FFmpeg 8.1 | the same disc with alpha, interlaced |
| `pillow-baseline.jpg` `pillow-progressive.jpg` | Pillow 12.2.0 | the same disc at quality 80, with 4:2:0 and 4:4:4 colours |
| `pillow-turned.jpg` | Pillow 12.2.0 | the first of them, taken with the camera on its side (Exif orientation 6) |

The GIF and WebP samples of the same producer stand in `src/image.rs` as hexadecimal text. The digests the
tests compare decoded pixels with are those of Pillow's own `convert("RGBA").tobytes()`, of a photo after its
`ImageOps.exif_transpose`.
