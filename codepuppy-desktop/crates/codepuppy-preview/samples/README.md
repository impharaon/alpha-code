# Preview samples

Real output of the named producers, made for the converter and image tests on macOS 26.3. The content was
written for these tests. Nothing here is copied from a user or a third party.

| File | Producer | Content |
| --- | --- | --- |
| `python-docx.docx` | python-docx 1.2.0 | heading, runs, tab, 2×2 table, page break |
| `textutil.docx` | Apple `textutil -convert docx` | three paragraphs from HTML |
| `openpyxl.xlsx` | openpyxl 3.1.5 | two sheets, inline strings, a boolean, gaps between cells and rows |
| `xlsxwriter.xlsx` | XlsxWriter 3.2.9 | shared and rich strings, a formula with its result |
| `python-pptx.pptx` | python-pptx 1.0.2 | title slide, content slide with a table |
| `reportlab.pdf` | ReportLab 5.0.0 | two pages, ASCII85 and Flate, WinAnsi text |
| `quartz.pdf` | Apple Quartz PDFContext (`cupsfilter`) | subset fonts, `ToUnicode`, `ActualText` |
| `pillow.png` `pillow.jpg` | Pillow 12.2.0 | 48×32 pixels |

The GIF and WebP samples of the same producer stand in `src/image.rs` as hexadecimal text.
