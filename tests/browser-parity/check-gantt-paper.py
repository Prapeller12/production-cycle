import json
import sys
from pathlib import Path
import fitz
root=Path(sys.argv[1]);result={}
for size, expected in [('A4',(297,210)), ('A3',(420,297))]:
    with fitz.open(root/f'edge-gantt-{size}.pdf') as doc:
        pages=[page.get_text() for page in doc]
        assert len(pages)>1 and all(s.strip() for s in pages), (size,len(pages))
        for page in doc:
            assert all(abs(mm*72/25.4-val)<4 for mm,val in zip(expected,(page.rect.width,page.rect.height))), (size,page.rect)
            assert 'Этап' in page.get_text(), 'Missing axis heading'
        text=' '.join(pages)
        assert 'Диаграмма Ганта' in text and 'EDGE-LAST-51' in text
        # Every chart row has a bounded, rectangular printed bar; same-row line
        # segments and page rules alone must not pass the graphics check.
        bars=sum(1 for page in doc for draw in page.get_drawings() if draw['rect'].width>1 and 10<draw['rect'].height<24 and draw.get('fill') and draw.get('type') in ('f','fs'))
        assert bars>=51,(size,bars)
        result[size]={'pages':len(pages),'chartBarsOrFills':bars,'rows':51,'nativeEdgePdf':True}
(root/'edge-gantt-print.json').write_text(json.dumps(result,indent=2))
