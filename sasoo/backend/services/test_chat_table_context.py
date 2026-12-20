from pathlib import Path

import pymupdf

from services.chat_table_context import _excerpt, _select_tables, without_table_rows


def test_local_number_needs_printed_label_on_that_page(tmp_path: Path):
    with pymupdf.open() as pdf:
        for title in ("Table I", "Table II"):
            pdf.new_page().insert_text((60, 60), title)
        pdf.save(tmp_path / "paper.pdf")
    table = {"id": 2, "page_number": 2, "table_num": "Table 1", "caption": "",
             "markdown_text": "| A | B |\n|---|---|\n| x | 42 |", "extraction_status": "resolved"}
    assert not _select_tables([table], tmp_path, [(1, "")], "Table I에서 x?")
    table["page_number"] = 1
    assert _select_tables([table], tmp_path, [(1, "")], "Table I에서 x?")[0]["table_num"] == "Table I"


def test_cached_duplicate_is_removed_but_prose_and_different_columns_survive():
    table = "| Model | IS |\n|---|---|\n| SR3 | 180.1 |"
    other = "| Model | Rate |\n|---|---|\n| SR3 | 0.8 |"
    result = without_table_rows("Method details\n" + table.replace("180.1", "150.1") + "\n\n" + other,
                                [{"text": table}])
    assert "150.1" not in result
    assert "Method details" in result
    assert other in result


def test_long_table_keeps_columns_and_complete_matching_row():
    rows = [f"| Group {i} | {i}.125 |" for i in range(180)]
    rows[-1] = "| target | 179.125 |"
    header = "| Group | Measurement |\n|---|---|"
    text, truncated = _excerpt("\n".join([header, *rows]), {"target"})
    assert truncated and len(text) <= 1200
    assert text.startswith(header) and text.endswith(rows[-1])
    assert _excerpt(header + "\n| target | " + "x" * 1300 + " |", {"target"}) == ("", True)
