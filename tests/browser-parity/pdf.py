from pathlib import Path
import sys
import pymupdf
for name in ("edge", "chrome", "firefox", "yandex"):
    with pymupdf.open(Path(sys.argv[1]) / (name + "-structure.pdf")) as document:
        pages = [p.get_text().strip() for p in document]
        assert pages and all(pages), (name, "empty page")
        assert "Проверка обмена" in " ".join(pages), (name, pages[0][:220])
        print(name, len(pages), "pages, signed fixture project in printed text")
