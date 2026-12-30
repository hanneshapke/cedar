#!/usr/bin/env python3
"""Extract the text of a document. cedar's `read_document` tool runs this inside the sandbox; it is
installed in the image as `cedar-read-document`.

    cedar-read-document [--pages RANGE] [--sheet NAME] [--rows RANGE] [--formulas] [--from N] -- PATH

Supported: PDF (pypdf), Word .docx (cedar_office), Excel .xlsx/.xlsm (openpyxl, and cedar_office for
the formulas and the charts of chart sheets), PowerPoint .pptx (python-pptx, and cedar_office for the
charts), CSV/TSV, and HTML.
The format is chosen by file content where it can be (PDF and the zip-based Office formats),
otherwise by extension. Tables are printed as Markdown tables. A Word document comes with its
headers, footers, notes and text boxes, and its tracked changes and comments marked where they are.
RANGE is 1-based: "3", "2-5", "7-", or a comma-separated list of those. --pages selects PDF pages or
slides; --sheet and --rows select spreadsheet data (the header row is always printed); --formulas
shows the formula of each cell of a workbook next to its value.

The text goes to stdout, starting with a one-line summary of the document. Output stops after
MAX_OUTPUT characters, since cedar cuts it much shorter anyway. --from N writes the same text less its
first N bytes: cedar cuts a long text where its output limit is, tells the byte it stopped at, and
reads on from there. Warnings go to stderr; a failure prints its reason to stderr and exits 1.
"""

import argparse
import collections
import csv
import html
import io
import os
import re
import sys
import zipfile

try:
    from cedar_office import Archive, OfficeError, charts, excel, word
    from cedar_office.archive import parse_xml
except ImportError:
    # An image built before cedar_office was added still reads a PDF, a CSV or an HTML file; for a
    # Word, Excel or PowerPoint file it says what it lacks (see `need_office`). An image whose
    # cedar_office is older than cedar is turned away the same way, by `--min-contract` (see
    # `CONTRACT`), rather than reading such a file with less than cedar promises.
    Archive = charts = excel = word = parse_xml = None

    class OfficeError(Exception):
        """Nothing raises this without the package; it is here for the `except` clauses."""


MAX_OUTPUT = 2_000_000

# The version of what this reader accepts and reports. cedar passes `--min-contract` with the version
# it needs; this is bumped whenever the reader gains a capability cedar must be able to require (a new
# argument, or a kind of content it now reports instead of leaving out without a word), so that an
# image older than cedar is told to rebuild rather than reading a file with less than cedar promises.
CONTRACT = 1


class Output:
    """Writes the text of the document, and stops the program once there is more than cedar could
    show. The first `start` bytes of the text are left out: this reads on where an earlier call was cut,
    and what it writes is the rest of the text that call would have written. A `start` that falls
    inside a character leaves out the whole of it."""

    def __init__(self, start=0):
        self.start = start
        self.skip = start  # the bytes of the text that are still to leave out
        self.size = 0  # the characters of the text, which the limit is on
        self.total = 0  # the bytes of the text so far, those that were left out too

    def write(self, text=""):
        self.put(text + "\n")
        self.size += len(text) + 1
        if self.size > MAX_OUTPUT:
            self.stop()

    def stop(self):
        """Ends the program where the text is cut, and says so."""
        self.put("\n[output stopped here; select a smaller part]\n")
        self.end()
        sys.exit(0)

    def put(self, text):
        data = text.encode("utf-8", errors="replace")
        self.total += len(data)
        if self.skip:
            if self.skip >= len(data):
                self.skip -= len(data)
                return
            data, self.skip = data[self.skip :], 0
            while data and data[0] & 0xC0 == 0x80:  # the rest of a character that was cut
                data = data[1:]
        sys.stdout.buffer.write(data)

    def end(self):
        """The text is all written, here or where it stops. A `start` that is not before its end is a
        mistake, and the error says how long the text is."""
        if self.start and self.start >= self.total:
            fail(f"from {self.start} is at or past the end of the text, which is {self.total} bytes long")
        sys.stdout.flush()


def fail(message):
    print(message, file=sys.stderr)
    sys.exit(1)


def warn(message):
    print(message, file=sys.stderr)


OFFICE_KINDS = {"docx": "a Word document", "xlsx": "an Excel workbook", "pptx": "a PowerPoint presentation"}


def need_office(path, kind):
    """Fails, with what to do, if the image has no cedar_office, which opens and reads these files."""
    if Archive is None:
        fail(
            f"{path} is {OFFICE_KINDS[kind]}, and this sandbox image is too old to read it: it has no "
            "cedar_office package; use the current cedar-sandbox image, or rebuild yours from sandbox/Dockerfile"
        )


def parse_spans(spec):
    """`spec` as a list of (start, end) spans, 1-based and inclusive; end is None for "N-"."""
    spans = []
    for part in spec.split(","):
        part = part.strip()
        if "-" in part:
            a, b = (x.strip() for x in part.split("-", 1))
            start, end = int(a), (int(b) if b else None)
        else:
            start = end = int(part)
        if start < 1 or (end is not None and end < start):
            raise ValueError(part)
        spans.append((start, end))
    return spans


def parse_range(spec, total):
    """The numbers up to `total` that `spec` selects, sorted, or None for "everything"."""
    if not spec:
        return None
    selected = set()
    for start, end in parse_spans(spec):
        selected.update(range(start, min(end or total, total) + 1))
    return sorted(selected)


def describe(numbers):
    """[1, 2, 3, 7] -> "1-3, 7"."""
    spans = []
    for n in numbers:
        if spans and n == spans[-1][1] + 1:
            spans[-1][1] = n
        else:
            spans.append([n, n])
    return ", ".join(str(a) if a == b else f"{a}-{b}" for a, b in spans)


def text_of(value):
    if value is None:
        return ""
    if isinstance(value, float) and value.is_integer():
        value = int(value)
    return str(value)


def cell(value):
    text = text_of(value).replace("\r\n", "\n").replace("\n", "<br>").replace("|", "\\|")
    return text.strip()


def table(rows, out):
    """Print rows (lists of values) as a Markdown table, the first row as the header."""
    rows = [[cell(v) for v in r] for r in rows]
    if not rows:
        return
    width = max(len(r) for r in rows)
    rows = [r + [""] * (width - len(r)) for r in rows]
    out.write("| " + " | ".join(rows[0]) + " |")
    out.write("|" + "---|" * width)
    for r in rows[1:]:
        out.write("| " + " | ".join(r) + " |")


def plural(n, word):
    return f"{n} {word}{'' if n == 1 else 's'}"


# ----------------------------------------------------------------------------------------------


def read_pdf(path, args, out):
    from pypdf import PdfReader

    reader = PdfReader(path)
    if reader.is_encrypted:
        try:
            if not reader.decrypt(""):
                fail(f"{path} is encrypted with a password")
        except Exception as e:  # noqa: BLE001
            fail(f"{path} is encrypted and cannot be read ({e})")
    total = len(reader.pages)
    pages = parse_range(args.pages, total)
    if pages is None:
        pages = list(range(1, total + 1))
    elif not pages:
        fail(f"{path} has {plural(total, 'page')}; nothing matches pages={args.pages}")
    title = (reader.metadata or {}).get("/Title") if reader.metadata else None
    summary = f"{path}: PDF, {plural(total, 'page')}"
    if title:
        summary += f", title {str(title).strip()!r}"
    if len(pages) < total:
        summary += f" (showing {describe(pages)})"
    out.write(summary)
    empty = []
    for n in pages:
        try:
            text = reader.pages[n - 1].extract_text() or ""
        except Exception as e:  # noqa: BLE001 - a broken page shouldn't lose the rest
            warn(f"page {n}: {e}")
            text = ""
        out.write()
        out.write(f"--- page {n} ---")
        if text.strip():
            out.write(text.strip())
        else:
            empty.append(n)
            out.write("[no text]")
    if empty and len(empty) == len(pages):
        warn("no text could be extracted; the PDF is probably scanned images (no OCR is available)")
    elif empty:
        warn(f"no text on page {describe(empty)} (images or scans)")


class Lines:
    """Takes what would be written, so that a part with no text can be left out."""

    def __init__(self):
        self.lines = []

    def write(self, text=""):
        self.lines.append(text)


def word_styles(doc):
    """The name of each style of a Word document, by its id."""
    names = {}
    for link in doc.relationships(doc.main).values():
        if link.kind == "styles" and not link.external and link.target in doc:
            for style in doc.xml(link.target).iter(word.qname("style")):
                name = style.find(word.qname("name"))
                if name is not None:
                    names[style.get(word.qname("styleId"))] = name.get(word.qname("val"), "")
    return names


UNREADABLE_CHART = "[chart: its data could not be read]"


def describe_chart(load):
    """The mark of a chart and its numbers as the rows of a table, from the root of its XML as `load()`
    gives it. A chart that can't be read is a line and a warning, for what is around it is still worth
    reading."""
    try:
        description = charts.describe(load())
    except Exception as e:  # noqa: BLE001
        warn(f"a chart could not be read ({e})")
        return UNREADABLE_CHART, []
    if description.problem:
        warn(f"a chart's numbers could not be read ({description.problem})")
    return description.mark, description.rows


MAX_PASSAGE = 80


def holds_text(revision):
    """Whether a tracked change holds text, or the mark of a paragraph, and not only calls of comments
    or of notes."""
    return any(
        isinstance(seg, word.Text)
        or (isinstance(seg, word.Marker) and seg.kind == word.PARAGRAPH_MARK)
        or (isinstance(seg, word.Revision) and holds_text(seg))
        for seg in revision.segments
    )


def covers(segments, mark):
    """Whether a paragraph is nothing but tracked changes of the kind of its mark, by its author, which
    then has nothing to add: a paragraph that was inserted or deleted whole, with its mark, is one
    change and not two."""
    author = mark.element.get(word.qname("author"))
    covered = False
    for seg in segments:
        if isinstance(seg, word.Text):
            if seg.text.strip():
                return False
        elif isinstance(seg, word.Revision):
            if seg.kind != mark.kind or seg.element.get(word.qname("author")) != author:
                return False
            covered = True
    return covered


class WordReader:
    """Shows the paragraphs of a Word document. It keeps what reading one paragraph leaves for the
    next: the text a comment is on, which can run over several paragraphs, and the tracked changes
    and comments shown, which the first line counts."""

    def __init__(self, doc):
        self.doc = doc
        self.links = {}  # the relationships of the part being shown
        self.pending = []  # the mark and the numbers of each chart shown, until they are written
        self.styles = word_styles(doc)
        self.comments = word.comments(doc)
        self.reading = {}  # comment id -> the text read since its passage began
        self.passages = {}  # comment id -> its passage, which is the text of its ranges once they have ended
        self.shown = set()  # the ids of the comments shown, which are shown once whatever their calls
        self.revision_authors = []  # one for each tracked change shown
        self.comment_authors = []  # one for each comment shown

    def start_part(self, part):
        """Starts showing `part`, whose relationships lead to the parts of its charts."""
        self.links = self.doc.relationships(part)

    def paragraph(self, p):
        """A paragraph as it is shown: its text, with a mark for each tracked change and each
        comment, note or chart called, where it is. The numbers of its charts are left to `take_charts`. A
        paragraph mark that is a tracked change comes last, as `¶`, unless the paragraph is all
        tracked changes of the same kind."""
        segments = word.segments(p)
        marks = [mark for mark in word.mark_changes(p) if not covers(segments, mark)]
        return self.show(segments + marks)

    def take_charts(self):
        """The mark and the numbers of the charts shown since the last call, to be written where
        they can be: after a paragraph, after a table, after a note."""
        taken, self.pending = self.pending, []
        return taken

    def chart(self, rid):
        """The mark of the chart that the relationship `rid` leads to. Its numbers are left in
        `pending`."""
        link = self.links.get(rid)

        def load():
            if link is None or link.external or link.target not in self.doc:
                raise OfficeError("its part is not in the document")
            return self.doc.xml(link.target)

        mark, rows = describe_chart(load)
        if rows:
            self.pending.append((mark, rows))
        return mark

    def show(self, segments, deleted=False):
        """`segments` as they are shown. In text that is deleted, the tracked changes inside it are part
        of the deletion, which is shown once."""
        shown = []
        for seg in segments:
            if isinstance(seg, word.Text):
                shown.append(seg.text)
                for passage in self.reading.values():
                    passage.append(seg.text)
            elif isinstance(seg, word.Revision):
                shown.append(self.revision(seg, deleted))
            elif seg.kind == "comment start":
                self.reading[seg.value] = []
            elif seg.kind == "comment end":
                self.end_passage(seg.value)
            elif seg.kind == "comment":
                shown.append(self.comment(seg.value))
            elif seg.kind == "footnote":
                shown.append(f"[^{seg.value}]")
            elif seg.kind == "endnote":
                shown.append(f"[^e{seg.value}]")
            elif seg.kind == "chart":
                shown.append(self.chart(seg.value))
            elif seg.kind == word.PARAGRAPH_MARK:
                shown.append("¶")
            else:  # "checkbox", "dropdown", "equation" or "symbol"
                shown.append(f"[{seg.kind}: {seg.value}]")
        return "".join(shown)

    def end_passage(self, id):
        """A range of a comment has ended: its text is the passage of the comment, or follows the passage
        of its earlier ranges, after `…`."""
        passage = "".join(self.reading.pop(id, []))
        self.passages[id] = f"{self.passages[id]} … {passage}" if id in self.passages else passage

    def revision(self, revision, deleted):
        """A tracked change as it is shown, `[deleted by Alice: 30]`, with what it holds shown as it would
        be anywhere, a comment or a note called in it included. A deletion that holds nothing but such
        calls, which is what Word makes of the call of a comment when the commented text is deleted, is
        not a change to show or to count: the calls are shown without it."""
        inside = self.show(revision.segments, deleted or revision.kind in word.GONE)
        if deleted or (revision.kind in word.GONE and not holds_text(revision)):
            return inside
        author = revision.element.get(word.qname("author")) or "unknown"
        self.revision_authors.append(author)
        return f"[{revision.kind} by {author}: {inside}]"

    def comment(self, id):
        """The mark of a comment where it is called, the first time it is: a comment on several ranges
        is called after each of them, and is one comment."""
        if id in self.shown:
            return ""
        self.shown.add(id)
        comment = self.comments.get(id)
        author = (comment.author if comment else "") or "unknown"
        self.comment_authors.append(author)
        passage = self.passages.get(id, "").strip()
        if len(passage) > MAX_PASSAGE:
            passage = passage[: MAX_PASSAGE - 1] + "…"
        on = f' on "{passage}"' if passage else ""
        return f"[comment by {author}{on}: {comment.text if comment else ''}]"

    def styled_line(self, p, text):
        """`text`, shown for the paragraph `p`, with the mark of a title, a heading or a list item."""
        style = p.find(f"{word.qname('pPr')}/{word.qname('pStyle')}")
        style = style.get(word.qname("val")) if style is not None else ""
        name = self.styles.get(style, style)
        heading = re.match(r"heading ?(\d)", name, re.I)
        if name.lower() == "title":
            return f"# {text}"
        if heading:
            return f"{'#' * min(int(heading.group(1)) + 1, 6)} {text}"
        if name.lower().startswith("list"):
            return f"- {text}"
        return text

    def cell_text(self, tc):
        """What a table cell holds, one paragraph to a line. Another table in it is written on one line."""
        lines = []
        for block in word.blocks(tc):
            if word.is_table(block):
                inner = "; ".join(" / ".join(row) for row in self.table_rows(block))
                lines.append(f"[nested table: {inner}]")
                continue
            text = self.paragraph(block).strip()
            if text:
                lines.append(text)
            for box in word.text_boxes(block):
                lines += [f"[text box] {line}" for line in self.cell_text(box).split("\n") if line]
        return "\n".join(lines)

    def table_rows(self, tbl):
        """The rows of a table as lists of text, a cell that takes several columns followed by empty
        ones, so that the columns stay in line. A row that is inserted or deleted as a tracked change,
        with the text in its cells left unmarked, is marked and counted once as its own change."""
        rows = []
        for tr in word.rows(tbl):
            row = []
            for tc in word.cells(tr):
                row.append("" if word.continues_above(tc) else self.cell_text(tc))
                row += [""] * (word.column_span(tc) - 1)
            change = word.row_change(tr)
            if change is not None and not any(
                next(tc.iter(change.element.tag), None) is not None for tc in word.cells(tr)
            ):
                author = change.element.get(word.qname("author")) or "unknown"
                self.revision_authors.append(author)
                row = [f"[{change.kind} by {author}: {c}]" if c.strip() else c for c in row]
            rows.append(row)
        return rows

    def blocks(self, container, out, box=""):
        """The paragraphs and tables of a body, a header or a text box. A text box follows the
        paragraph that holds it, each of its paragraphs marked with `box`."""
        for block in word.blocks(container):
            if word.is_table(block):
                out.write()
                table(self.table_rows(block), out)
                out.write()
                # The charts in its cells have their mark there, and their numbers here.
                for mark, rows in self.take_charts():
                    out.write(mark)
                    table(rows, out)
                    out.write()
                continue
            text = self.paragraph(block).strip()
            numbers = self.take_charts()
            if text:
                out.write(box + text if box else self.styled_line(block, text))
                for _, rows in numbers:
                    table(rows, out)
                out.write()
            for content in word.text_boxes(block):
                self.blocks(content, out, box="[text box] ")

    def notes(self, root, out, call):
        """The footnotes or endnotes of a part, as `[^1]: text` (`call` is what goes before the
        number of an endnote), without the separators Word puts there."""
        for note in root:
            if note.tag not in (word.qname("footnote"), word.qname("endnote")):
                continue
            if note.get(word.qname("type")) in NOTE_SEPARATORS:
                continue
            texts = [self.paragraph(p).strip() for p in word.paragraphs(note)]
            texts = [t for t in texts if t]
            numbers = self.take_charts()
            if texts:
                out.write(f"[^{call}{note.get(word.qname('id'))}]: " + "\n    ".join(texts))
                for mark, rows in numbers:
                    out.write(mark)
                    table(rows, out)
                out.write()


NOTE_SEPARATORS = {"separator", "continuationSeparator", "continuationNotice"}


def counted(count, noun, authors):
    """"4 tracked changes (by Alice, Bob)": the authors once each, in the order they come."""
    return f"{plural(count, noun)} (by {', '.join(dict.fromkeys(authors))})"


def read_docx(path, args, out):
    with Archive(path) as doc:
        parts = word.parts(doc)
        reader = WordReader(doc)
        body = parts[0][1].find(word.qname("body"))
        n_tables = 0 if body is None else sum(1 for b in word.blocks(body) if word.is_table(b))
        # What is shown is collected first: the first line says how many tracked changes and
        # comments there are, and they are counted as they are shown.
        shown = Lines()
        reader.start_part(doc.main)
        if body is not None:
            reader.blocks(body, shown)
        kinds = {link.target: link.kind for link in doc.relationships(doc.main).values()}
        how_many = collections.Counter(kinds[name] for name, _ in parts[1:])
        seen = collections.Counter()
        for name, root in parts[1:]:
            kind = kinds[name]
            seen[kind] += 1
            lines = Lines()
            reader.start_part(name)
            if kind in ("footnotes", "endnotes"):
                reader.notes(root, lines, "e" if kind == "endnotes" else "")
            else:
                reader.blocks(root, lines)
            if any(line.strip() for line in lines.lines):
                shown.write(f"--- {kind if how_many[kind] == 1 else f'{kind} {seen[kind]}'} ---")
                shown.lines += lines.lines
        summary = f"{path}: Word document, {plural(n_tables, 'table')}"
        if reader.revision_authors:
            summary += ", " + counted(len(reader.revision_authors), "tracked change", reader.revision_authors)
        formatting = [author or "unknown" for _, root in parts for author in word.format_authors(root)]
        if formatting:
            summary += ", " + counted(len(formatting), "formatting change", formatting) + " not shown"
        if reader.comment_authors:
            summary += ", " + counted(len(reader.comment_authors), "comment", reader.comment_authors)
        out.write(summary)
        out.write()
        for line in shown.lines:
            out.write(line)


def with_formulas(row, number, formulas):
    """`row`, the cells of row `number` of a sheet, with each cell that holds a formula shown with it:
    `30 [=SUM(B2:B3)]`, or `[=B4*2, no value]` for a formula nobody calculated, which would
    otherwise look like an empty cell."""
    row = list(row)
    for j, value in enumerate(row):
        f = formulas.get((number, j + 1))
        if f is not None:
            row[j] = f"[={f.text}, no value]" if not f.has_value else f"{text_of(value)} [={f.text}]"
    return row


def row_cost(cells):
    """The output budget a row uses: its cells up to the last non-empty one. Trailing empty cells,
    which openpyxl reports for a row that has a formatted but empty cell far to the right, are left
    out, since they are trimmed from what is shown and would otherwise exhaust the budget."""
    last = 0
    for j, value in enumerate(cells):
        if value not in (None, ""):
            last = j + 1
    return sum(len(text_of(v)) + 3 for v in cells[:last])


def in_spans(spans, i):
    """Whether the number `i` is in one of the (start, end) spans."""
    return any(s <= i and (e is None or i <= e) for s, e in spans)


def last_of(spans):
    """The last number that the spans take in, or None if there are no spans or one has no end."""
    return None if spans is None or any(e is None for _, e in spans) else max(e for _, e in spans)


def sheet_rows(rows, args, out, label, formulas=None):
    """Print the header row plus the selected data rows from an iterator of row sequences. `formulas`
    maps (row, column) of the sheet, 1-based, to the formula the cell holds, to show it."""
    rows = iter(rows)
    header = next(rows, None)
    if header is None:
        out.write(f"## {label} (empty)")
        out.write()
        return
    formulas = formulas or {}
    spans = parse_spans(args.rows) if args.rows else None
    # Without an open-ended span, reading can stop after the last selected row; and it stops when what
    # was picked is more than can be written, for a sheet is read as a stream and not kept whole.
    last = last_of(spans)
    picked, count, complete, full = [with_formulas(header, 1, formulas)], 0, True, False
    room = MAX_OUTPUT
    for i, row in enumerate(rows, start=1):
        if last is not None and i > last:
            complete = False
            break
        count = i
        if spans is None or in_spans(spans, i):
            cells = with_formulas(row, i + 1, formulas)
            picked.append(cells)
            room -= row_cost(cells)
            if room < 0:
                complete, full = False, True
                break
    # Trailing empty columns (openpyxl reports formatted-but-empty cells) only add noise.
    width = max(
        (max((j + 1 for j, v in enumerate(r) if v not in (None, "")), default=0) for r in picked),
        default=0,
    )
    picked = [r[:width] for r in picked]
    total = plural(count, "data row") if complete else f"at least {plural(count, 'data row')}"
    if spans is None:
        out.write(f"## {label} ({total})")
    else:
        out.write(f"## {label} ({total}; showing {plural(len(picked) - 1, 'row')} of rows {args.rows})")
    out.write()
    if width:
        table(picked, out)
    if full:
        # The picked rows are more than cedar could show; stop where they are cut.
        out.stop()
    out.write()


# The most formulas kept to be shown across all sheets, which bounds the memory they take.
MAX_FORMULAS_KEPT = 200_000


def sheet_formulas(path, names, args):
    """The formulas of the sheets `names`: how many there are, how many hold no value, and for each
    sheet the formulas to show, by (row, column). With `--formulas` that is every formula;
    without it, only those that hold no value. With `--rows` they are those of the rows shown, and
    a sheet is not read past the last of them."""
    spans = parse_spans(args.rows) if args.rows else None
    last = last_of(spans)
    kept, total, without, cut = {}, 0, 0, False
    kept_count = 0  # bounds the formulas held across all sheets, not per sheet
    with Archive(path) as doc:
        parts = dict(excel.sheets(doc))
        for name in names:
            found = kept[name] = {}
            # The header is row 1 of the sheet, and data row N is row N + 1.
            read_to = None if last is None else last + 1
            for f in excel.formulas(doc, parts[name], read_to, args.formulas) if name in parts else ():
                if spans is not None and f.row > 1 and not in_spans(spans, f.row - 1):
                    continue
                total += 1
                without += not f.has_value
                if args.formulas or not f.has_value:
                    if kept_count < MAX_FORMULAS_KEPT:
                        found[(f.row, f.column)] = f
                        kept_count += 1
                    else:
                        cut = True
    if cut:
        warn(f"{plural(MAX_FORMULAS_KEPT, 'formula')} are shown at most; the others are counted only")
    return kept, total, without


def show_chart_sheet(doc, name, part, out):
    """A chart sheet, which holds a chart and no cell: its name, then its chart as on a slide. A chart
    that can't be read is a line, and the sheets after it are read."""
    out.write(f"## Sheet: {name} (chart sheet)")
    out.write()
    try:
        parts = excel.chart_parts(doc, part)
    except Exception as e:  # noqa: BLE001 - what is on the sheets after it is still worth reading
        warn(f"a chart could not be read ({e})")
        out.write(UNREADABLE_CHART)
        parts = []

    def load(target):
        if target is None:
            raise OfficeError("its part is not in the document")
        return doc.xml(target)

    for target in parts:
        show_chart(lambda target=target: load(target), out)
    out.write()


def read_xlsx(path, args, out):
    import openpyxl

    wb = openpyxl.load_workbook(path, read_only=True, data_only=True)
    names = wb.sheetnames
    if args.sheet:
        matches = [n for n in names if n == args.sheet] or [
            n for n in names if n.lower() == args.sheet.lower()
        ]
        if not matches:
            fail(f"{path} has no sheet {args.sheet!r}; its sheets are: {', '.join(names)}")
        names = matches[:1]
    with Archive(path) as doc:
        chart_sheets = dict(excel.chart_sheets(doc))
        formulas, total, without = sheet_formulas(path, [n for n in names if n not in chart_sheets], args)
        summary = f"{path}: Excel workbook, {plural(len(wb.sheetnames), 'sheet')}: {', '.join(wb.sheetnames)}"
        if total:
            where = f" in rows {args.rows}" if args.rows else ""
            if len(names) < len(wb.sheetnames):
                where += f" of sheet {names[0]}" if args.rows else f" in sheet {names[0]}"
            summary += f", {plural(total, 'formula')}{where}, {without} without a value"
        out.write(summary)
        out.write()
        for name in names:
            if name in chart_sheets:
                show_chart_sheet(doc, name, chart_sheets[name], out)
            else:
                sheet_rows(wb[name].iter_rows(values_only=True), args, out, f"Sheet: {name}", formulas[name])
    wb.close()


def pptx_shapes(shapes):
    """The shapes of a slide in order, with what a group holds in the place of the group."""
    from pptx.shapes.group import GroupShape

    for shape in shapes:
        if isinstance(shape, GroupShape):
            yield from pptx_shapes(shape.shapes)
        else:
            yield shape


def show_chart(load, out):
    """A chart as its kind and title, then its numbers as a table, from the root of its XML as `load()`
    gives it. A chart by category has a series to a column and a category to a row; the points of a
    scatter or bubble chart are a row each."""
    mark, rows = describe_chart(load)
    out.write(mark)
    if rows:
        table(rows, out)


def read_pptx(path, args, out):
    from pptx import Presentation

    prs = Presentation(path)
    total = len(prs.slides)
    slides = parse_range(args.pages, total)
    if slides is None:
        slides = list(range(1, total + 1))
    elif not slides:
        fail(f"{path} has {plural(total, 'slide')}; nothing matches pages={args.pages}")
    summary = f"{path}: PowerPoint, {plural(total, 'slide')}"
    if len(slides) < total:
        summary += f" (showing {describe(slides)})"
    out.write(summary)
    for n in slides:
        slide = prs.slides[n - 1]
        out.write()
        title_shape = slide.shapes.title
        title = title_shape.text_frame.text.strip() if title_shape is not None and title_shape.has_text_frame else ""
        out.write(f"--- slide {n}{': ' + title if title else ''} ---")
        title_id = title_shape.shape_id if title_shape is not None else None
        for shape in pptx_shapes(slide.shapes):
            if shape.shape_id == title_id:
                continue
            if getattr(shape, "has_table", False) and shape.has_table:
                table([[c.text for c in row.cells] for row in shape.table.rows], out)
            elif shape.has_chart:
                show_chart(lambda: parse_xml(shape.chart_part.blob, "a chart"), out)
            elif shape.has_text_frame:
                for p in shape.text_frame.paragraphs:
                    text = "".join(r.text for r in p.runs).strip()
                    if text:
                        out.write(("  " * p.level) + "- " + text)
        if slide.has_notes_slide:
            notes = slide.notes_slide.notes_text_frame.text.strip()
            if notes:
                out.write(f"[notes] {notes}")


def read_delimited(path, args, out, delimiter=None):
    with open(path, "rb") as f:
        raw = f.read()
    for encoding in ("utf-8-sig", "cp1252", "latin-1"):
        try:
            text = raw.decode(encoding)
            break
        except UnicodeDecodeError:
            continue
    if delimiter is None:
        try:
            delimiter = csv.Sniffer().sniff(text[:20000], delimiters=",;\t|").delimiter
        except csv.Error:
            delimiter = ","
    name = {",": "CSV", "\t": "TSV", ";": "CSV (semicolon-separated)", "|": "CSV (pipe-separated)"}[delimiter]
    out.write(f"{path}: {name}")
    out.write()
    sheet_rows(csv.reader(io.StringIO(text), delimiter=delimiter), args, out, "Rows")


class _Tags:
    SKIP = {"script", "style", "noscript", "template", "svg", "head"}
    BLOCK = {"p", "div", "br", "li", "tr", "h1", "h2", "h3", "h4", "h5", "h6", "section",
             "article", "header", "footer", "blockquote", "pre", "table", "ul", "ol", "dt", "dd"}


def read_html(path, args, out):
    from html.parser import HTMLParser

    class Parser(HTMLParser):
        def __init__(self):
            super().__init__(convert_charrefs=True)
            self.parts, self.skip, self.title, self.in_title = [], 0, "", False

        def handle_starttag(self, tag, attrs):
            if tag in _Tags.SKIP:
                self.skip += 1
            if tag == "title":
                self.in_title = True
            if tag in _Tags.BLOCK:
                self.parts.append("\n")
            m = re.fullmatch(r"h([1-6])", tag)
            if m and not self.skip:
                self.parts.append("#" * int(m.group(1)) + " ")
            if tag == "li" and not self.skip:
                self.parts.append("- ")

        def handle_endtag(self, tag):
            if tag in _Tags.SKIP and self.skip:
                self.skip -= 1
            if tag == "title":
                self.in_title = False
            if tag in _Tags.BLOCK:
                self.parts.append("\n")

        def handle_data(self, data):
            if self.in_title:
                self.title += data
            elif not self.skip:
                self.parts.append(data)

    with open(path, "rb") as f:
        source = f.read().decode("utf-8", errors="replace")
    p = Parser()
    p.feed(source)
    text = "".join(p.parts)
    lines = [re.sub(r"[ \t\r\f\v]+", " ", l).strip() for l in text.split("\n")]
    text = re.sub(r"\n{3,}", "\n\n", "\n".join(lines)).strip()
    summary = f"{path}: HTML"
    if p.title.strip():
        summary += f", title {html.unescape(p.title.strip())!r}"
    out.write(summary)
    out.write()
    out.write(text)


# ----------------------------------------------------------------------------------------------

READERS = {
    "pdf": read_pdf,
    "docx": read_docx,
    "xlsx": read_xlsx,
    "pptx": read_pptx,
    "csv": read_delimited,
    "tsv": lambda p, a, o: read_delimited(p, a, o, "\t"),
    "html": read_html,
}

EXTENSIONS = {
    ".pdf": "pdf", ".docx": "docx", ".docm": "docx", ".xlsx": "xlsx", ".xlsm": "xlsx",
    ".pptx": "pptx", ".pptm": "pptx", ".csv": "csv", ".tsv": "tsv", ".tab": "tsv",
    ".html": "html", ".htm": "html", ".xhtml": "html",
}

LEGACY = {".doc": "Word 97-2003", ".xls": "Excel 97-2003", ".ppt": "PowerPoint 97-2003"}


def detect(path):
    """The reader for `path`: by magic bytes for PDF and Office zips, otherwise by extension."""
    with open(path, "rb") as f:
        head = f.read(1024)
    if head.startswith(b"%PDF-"):
        return "pdf"
    # Whatever its first bytes are: a zip file can be preceded by anything, and a library opens it as
    # well. Opening it through cedar_office refuses a document that is too large before any library
    # parses it.
    if Archive is not None and zipfile.is_zipfile(path):
        with Archive(path) as doc:
            if doc.kind:
                return doc.kind
    ext = os.path.splitext(path)[1].lower()
    if ext in LEGACY:
        fail(f"{path} is a legacy {LEGACY[ext]} file, which can't be read here; save it as "
             f"{ext}x instead")
    if ext in EXTENSIONS:
        return EXTENSIONS[ext]
    if re.match(rb"\s*(<!doctype html|<html)", head, re.I):
        return "html"
    fail(f"{path}: unsupported format; read_document handles PDF, .docx, .xlsx, .pptx, CSV/TSV, "
         "and HTML (use read_file for plain text)")


def main():
    parser = argparse.ArgumentParser(description="Extract the text of a document.")
    parser.add_argument("--pages")
    parser.add_argument("--sheet")
    parser.add_argument("--rows")
    parser.add_argument("--formulas", action="store_true")
    parser.add_argument("--from", dest="start", type=int, default=0)
    # The reader version cedar needs; cedar sends it for Office files, the ones whose reading has
    # grown. A reader older than cedar does not know this argument and argparse turns it away; one
    # that knows it but is below the version says so right here. Either way cedar says to rebuild.
    parser.add_argument("--min-contract", dest="min_contract", type=int, default=0, help=argparse.SUPPRESS)
    parser.add_argument("path")
    args = parser.parse_args()

    if args.min_contract > CONTRACT:
        fail(
            f"this sandbox image's cedar-read-document is contract {CONTRACT}, but cedar needs "
            f"{args.min_contract}: it is too old to read Word, Excel or PowerPoint fully; use the "
            "current cedar-sandbox image, or rebuild yours from sandbox/Dockerfile"
        )

    if args.start < 0:
        fail(f"invalid --from {args.start}; it is a number of bytes, 0 or more")

    for name in ("pages", "rows"):
        value = getattr(args, name)
        if value:
            try:
                parse_spans(value)
            except ValueError:
                fail(f"invalid {name} {value!r}; use forms like 3, 2-5, 7-, or 1,4-6")

    if not os.path.exists(args.path):
        fail(f"{args.path}: no such file")
    if os.path.isdir(args.path):
        fail(f"{args.path} is a directory")

    try:
        kind = detect(args.path)
        if kind in OFFICE_KINDS:
            need_office(args.path, kind)
        if kind in ("xlsx", "pptx"):
            # openpyxl and python-pptx open the zip file themselves, and inflate a part whole whatever
            # size it says it is: the parts are inflated here, a block at a time, before they have it.
            with Archive(args.path) as doc:
                doc.verify()
    except OfficeError as e:
        fail(str(e))
    out = Output(args.start)
    try:
        READERS[kind](args.path, args, out)
    except ImportError as e:  # pragma: no cover - depends on the image
        fail(f"reading {kind} files is not available in this sandbox image ({e})")
    except SystemExit:
        raise
    except OfficeError as e:
        fail(str(e))
    except Exception as e:  # noqa: BLE001 - whatever the parser raises is the reason to report
        fail(f"cannot read {args.path} as {kind}: {e}")
    out.end()


if __name__ == "__main__":
    main()
