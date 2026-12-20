"""Keep a table's stored cells and physical page together in chat evidence."""
import re
import unicodedata
from pathlib import Path

import pymupdf

from models import database
from services.concurrency import run_chat_blocking
from services.document_manifest import parse_table_label, strip_caption_decoration


_REFERENCE = re.compile(r"(?<!\w)(?:table|tbl\.?|표)\s*([0-9]{1,2}[a-z]?|[ivx]+)(?![a-z0-9]|\.\d)", re.I)
_WORD = re.compile(r"[a-z0-9]+|[가-힣]+")
_BUDGET = 1200


def _labels(text):
    labels = []
    for match in _REFERENCE.finditer(unicodedata.normalize("NFKC", text)):
        label = parse_table_label("Table " + match[1].upper())
        if label:
            labels.append((label[1], label[2]))
    return labels


def _excerpt(markdown, terms):
    if len(markdown) <= _BUDGET:
        return markdown, False
    # Split only after complete markdown rows. A cell may contain a newline.
    rows = re.split(r"(?<=\|)\s*\n(?=\s*\|)", markdown)
    header = rows[:2]
    body = rows[2:]
    if not body:
        return "", True

    def relevance(index):
        return len(terms.intersection(_WORD.findall(body[index].lower())))

    # Keep consecutive rows so a gap cannot silently change a group heading.
    best = max(range(len(body)), key=relevance)
    size = sum(len(line) + 1 for line in header) + len(body[best])
    if size > _BUDGET:
        return "", True
    first, last = best, best + 1
    while first > 0 and size + len(body[first - 1]) + 1 <= _BUDGET:
        first -= 1
        size += len(body[first]) + 1
    while last < len(body) and size + len(body[last]) + 1 <= _BUDGET:
        size += len(body[last]) + 1
        last += 1
    return "\n".join(header + body[first:last]), True


def _printed_label(text):
    text = unicodedata.normalize("NFKC", strip_caption_decoration(text)).strip()
    label = parse_table_label(text)
    return (text[:label[3]], (label[1], label[2].upper())) if label else None


def _page_label(paper_dir, page):
    """A local ordinal alone does not identify a printed table."""
    pdfs = list(Path(paper_dir).glob("*.pdf"))
    if len(pdfs) != 1 or not isinstance(page, int) or page < 1:
        return None
    try:
        with pymupdf.open(pdfs[0]) as pdf:
            if page > len(pdf):
                return None
            lines = pdf[page - 1].get_text().splitlines()
    except (OSError, RuntimeError, ValueError):
        return None
    labels = {}
    for line in lines:
        line = line.strip()
        label = _printed_label(line)
        if label and re.fullmatch(r"(?:[.:]\s*.*)?", line[len(label[0]):].strip()):
            labels[label[1]] = label
    return next(iter(labels.values())) if len(labels) == 1 else None


def without_table_rows(text, tables):
    """Keep prose and unrelated tables, but omit duplicate cached table rows."""
    if not tables or "|" not in text:
        return text
    def cells(row):
        return tuple(cell.strip().strip("*").casefold() for cell in row.strip().strip("|").split("|"))

    def omit_duplicate(match):
        lines = match[0].splitlines()
        header = cells(lines[0])
        body_labels = {cells(line)[0] for line in lines[2:]}
        for table in tables:
            saved = table["text"].splitlines()
            if cells(saved[0]) == header and any(cells(line)[0] in body_labels for line in saved[2:]):
                return ""
        return match[0]

    return re.sub(r"(?m)(?:^[ \t]*\|[^\n]*\|[ \t]*(?:\n|$))+", omit_duplicate, text)


async def table_evidence(paper_id: int, paper_dir: Path, question: str) -> list[dict]:
    requested = _labels(question)
    if not requested:
        return []
    rows = await database.fetch_all(
        """SELECT id, table_num, caption, page_number, markdown_text, extraction_status
           FROM tables WHERE paper_id = ? AND markdown_text IS NOT NULL
             AND COALESCE(extraction_status, '') != 'rejected'
           ORDER BY page_number, id""", (paper_id,),
    )
    return await run_chat_blocking(_select_tables, rows, paper_dir, requested, question)


def _select_tables(rows, paper_dir, requested, question):
    page_labels = {}
    terms = set(_WORD.findall(_REFERENCE.sub(" ", question).lower()))
    chunks = []
    for target in dict.fromkeys(requested):
        candidates = []
        for row in rows:
            # Prefer a numbered caption. Legacy table_num values can be local ordinals.
            caption = row["caption"] or ""
            label = _printed_label(caption)
            page = row["page_number"]
            if not label and target in _labels(row["table_num"] or ""):
                if page not in page_labels:
                    page_labels[page] = _page_label(paper_dir, page)
                label = page_labels[page]
            if not label or label[1] != target:
                continue
            markdown = (row["markdown_text"] or "").strip()
            excerpt, truncated = _excerpt(markdown, terms)
            if not excerpt:
                continue
            score = len(terms.intersection(_WORD.findall((caption + " " + markdown).lower())))
            candidates.append((score, {
                "table_id": row["id"], "table_num": label[0],
                "page": page if isinstance(page, int) and page > 0 else None,
                "text": excerpt, "truncated": truncated,
                "extraction_status": row["extraction_status"] or "unknown",
            }))
        if candidates:
            best = max(score for score, _ in candidates)
            chunks.extend(chunk for score, chunk in candidates if score == best)
    return chunks[:4]
