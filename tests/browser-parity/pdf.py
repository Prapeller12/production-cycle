import json
from pathlib import Path
import sys
import pymupdf

results = []
root = Path(sys.argv[1])
for browser in ("edge", "chrome", "firefox", "yandex"):
    for report in ("structure", "gantt-a4", "gantt-a3"):
        with pymupdf.open(root / f"{browser}-{report}.pdf") as document:
            texts = [page.get_text().strip() for page in document]
            assert texts and all(texts), (browser, report, "empty page")
            title = "Структура подчинённости" if report == "structure" else "Диаграмма Ганта"
            assert title in texts[0] and "Проверка обмена" in texts[0], (browser, report, texts[0][:240])
            dims = [420, 297] if report.endswith("a3") else [297, 210]
            for page in document:
                actual = [page.rect.width * 25.4 / 72, page.rect.height * 25.4 / 72]
                assert all(abs(x - y) < 2 for x, y in zip(actual, dims)), (browser, report, actual, dims)
            results.append(dict(browser=browser, report=report, pages=len(texts), paper_mm=dims))
(root / "print-results.json").write_text(json.dumps(results, indent=2), encoding="utf-8")
print("PDF PASS", len(results), "reports with correct dimensions and no empty pages.")
