"""The text of a Word document, in one place.

What a paragraph says is worked out here and nowhere else: the pieces of text it holds, each with
the element that holds it, and its text, which is the pieces joined, nothing else: no strip, no
change to spaces. What `cedar-read-document` adds around it (a heading's `#`, a list's `-`, marks
for tracked changes and comments) is added when it shows the text, and is not part of it.
"""

from collections import namedtuple
from functools import partial

from .archive import OfficeError, mib
from .namespaces import C, CX, M, MC, R, W, qualified

_w = partial(qualified, W)
# For the readers of what the functions here give: `qname("p")` is the tag of a paragraph.
qname = _w

_T = _w("t")
_P = _w("p")
_TBL = _w("tbl")
_TR = _w("tr")
_TC = _w("tc")
_TXBX = _w("txbxContent")
_FALLBACK = qualified(MC, "Fallback")

# Elements that only hold blocks, rows or cells for something else: the content of a content
# control, custom XML. Reading goes through them.
_TRANSPARENT = {_w("sdt"), _w("sdtContent"), _w("customXml")}

# The kinds of part related to the body that hold text, in the order they are read after it.
_TEXT_PARTS = ("header", "footer", "footnotes", "endnotes")

# Elements of a run that stand for a character of their own, and the character.
_CHARACTERS = {
    _w("tab"): "\t",
    _w("ptab"): "\t",
    _w("br"): "\n",
    _w("cr"): "\n",
    _w("noBreakHyphen"): "-",
}

# What is not read for text inside a paragraph. Properties; the instruction of a field, which is
# hidden, while its result is shown; drawings and text boxes, whose paragraphs are paragraphs of
# their own; the properties of a content control; and the copy of a drawing that Word keeps for
# programs that don't know the new one. (Text that is pending deletion is read, as a `Revision`,
# for a reader to show; `pieces` leaves it out.)
_NOT_TEXT = {
    _w(name)
    for name in (
        "pPr", "rPr", "instrText", "delText",
        "drawing", "pict", "object", "txbxContent", "p", "sdtPr", "sdtEndPr",
    )
} | {_FALLBACK}


def parts(doc):
    """The parts of a Word document that hold text, in reading order, as `(name, root)`: the body,
    then the headers, the footers, the footnotes and the endnotes. Comments are not the text of the
    document; they are read as comments. Their trees are all in memory together, so the XML of all
    of them is held to what the sandbox can hold (`doc.limits.xml`), though each is smaller than that."""
    body = doc.main
    if body is None:
        raise OfficeError(f"{doc.path} is not a Word document: it has no main part")
    related = [link for link in doc.relationships(body).values() if not link.external]
    names = [body]
    for kind in _TEXT_PARTS:
        names += [link.target for link in related if link.kind == kind and link.target in doc]
    names = list(dict.fromkeys(names))
    xml = sum(doc.size(name) for name in names)
    if xml > doc.limits.xml:
        raise OfficeError(
            f"{doc.path} has {mib(xml)} of XML in the parts that hold its text, "
            f"more than the {mib(doc.limits.xml)} cedar reads of a Word document; "
            "split it into smaller documents and try again"
        )
    return [(name, doc.xml(name)) for name in names]


def paragraphs(root):
    """The paragraphs `w:p` of a part, in reading order: those of tables, content controls and text
    boxes too, a text box's after the paragraph that holds it. The copy of a text box that Word keeps
    for old readers (`mc:Fallback`) is not read, so that each is read once."""
    for child in root:
        if child.tag == _FALLBACK:
            continue
        if child.tag == _P:
            yield child
        yield from paragraphs(child)


def _inside(parent, tags):
    for child in parent:
        if child.tag in tags:
            yield child
        elif child.tag in _TRANSPARENT:
            yield from _inside(child, tags)


def blocks(container):
    """The paragraphs `w:p` and tables `w:tbl` that a body, a table cell, a text box, a header or a
    note holds directly, in order, looking through content controls."""
    return _inside(container, {_P, _TBL})


def is_table(block):
    return block.tag == _TBL


def rows(table):
    """The rows `w:tr` of a table."""
    return _inside(table, {_TR})


def cells(row):
    """The cells `w:tc` of a row."""
    return _inside(row, {_TC})


# A table in Word has at most 63 columns, so a cell takes no more than that, whatever the file says: it
# can say twenty million, and a row of that many cells fills the memory.
MAX_COLUMNS = 63


def column_span(cell):
    """How many columns of the table a cell takes, from 1 to `MAX_COLUMNS`."""
    span = cell.find(f"{_w('tcPr')}/{_w('gridSpan')}")
    try:
        columns = int(span.get(_w("val"), "1")) if span is not None else 1
    except ValueError:
        columns = 1
    return max(1, min(columns, MAX_COLUMNS))


def continues_above(cell):
    """Whether a cell is a continuation of the cell above it, merged with it."""
    merge = cell.find(f"{_w('tcPr')}/{_w('vMerge')}")
    return merge is not None and merge.get(_w("val")) != "restart"


def text_boxes(p):
    """The text boxes a paragraph holds, each as its `w:txbxContent` (read it with `blocks`), once:
    not the copy in `mc:Fallback`, and not the boxes inside these."""
    return list(_boxes(p))


def _boxes(element):
    for child in element:
        if child.tag == _FALLBACK:
            continue
        if child.tag == _TXBX:
            yield child
        else:
            yield from _boxes(child)


Text = namedtuple("Text", "element text")
Text.__doc__ = """Some characters, and the element that gives them: a `w:t`, `w:tab`, `w:br`, `w:cr`,
`w:noBreakHyphen` or `w:ptab`."""

Revision = namedtuple("Revision", "kind element segments")
Revision.__doc__ = """A tracked change `w:ins`, `w:del`, `w:moveTo` or `w:moveFrom`, with what it holds. Its
`kind` is "inserted", "deleted", "moved here" or "moved away"; the author is `element.get(w:author)`."""

Marker = namedtuple("Marker", "kind value")
Marker.__doc__ = """Something of the document that is at a place and holds no text. Its `kind` is "comment
start", "comment end", "comment" (the call of a comment), "footnote" or "endnote" (the call of a note),
with the id of the comment or of the note as its `value`; "checkbox", with "checked" or "unchecked" as
its `value`; "dropdown", with the entry chosen as its `value`, where a drop-down form field has no
text of its own; "equation", with the `m:t` of an equation end to end as its `value`; or "symbol",
with the font and the code of a `w:sym` (`Wingdings F0FE`) as its `value`; or "chart", with the
relationship id of the chart part as its `value` (`doc.relationships(part)` leads to the part, and
`cedar_office.charts.read_chart` reads it); or `PARAGRAPH_MARK` (see `mark_changes`). None of these is
text: `pieces` and `text` leave them out."""

_REVISIONS = {_w("ins"): "inserted", _w("del"): "deleted", _w("moveTo"): "moved here", _w("moveFrom"): "moved away"}
# The kinds of revision whose text is gone once the change is accepted.
GONE = {"deleted", "moved away"}

_MARKERS = {
    _w("commentRangeStart"): "comment start",
    _w("commentRangeEnd"): "comment end",
    _w("commentReference"): "comment",
    _w("footnoteReference"): "footnote",
    _w("endnoteReference"): "endnote",
}

_DELTEXT = _w("delText")
_FLDCHAR = _w("fldChar")
_SYM = _w("sym")
_DRAWING = _w("drawing")
# What a drawing says about a chart: an element `chart` of the chart namespace, or of the one of the
# extended charts, with the relationship id of the chart part.
_CHARTS = (qualified(C, "chart"), qualified(CX, "chart"))
_REL_ID = qualified(R, "id")

_OMATH = qualified(M, "oMath")
_MATH_T = qualified(M, "t")


def _is_on(element):
    """Whether an on/off element is on: present with no value, or with a value that says true."""
    return element.get(_w("val"), "true") in ("true", "1", "on")


def _checkbox(field):
    """"checked" or "unchecked" for the first `fldChar` of a legacy checkbox, or None if it is not
    one. The state is `w:checked` when the box was clicked, otherwise its default."""
    box = field.find(f"{_w('ffData')}/{_w('checkBox')}")
    if box is None or field.get(_w("fldCharType")) != "begin":
        return None
    checked, default = box.find(_w("checked")), box.find(_w("default"))
    state = _is_on(checked) if checked is not None else default is not None and _is_on(default)
    return "checked" if state else "unchecked"


def _choice(field):
    """The entry a legacy drop-down shows, for the `fldChar` that begins it, or None if it is not
    one. `w:result` is the index of the entry in the list, from 0; `w:default` is, if there is no
    `w:result` or it is outside the list; the first entry is, if there is neither."""
    drop = field.find(f"{_w('ffData')}/{_w('ddList')}")
    if drop is None:
        return None
    entries = [entry.get(_w("val"), "") for entry in drop.findall(_w("listEntry"))]
    for name in ("result", "default"):
        try:
            index = int(drop.find(_w(name)).get(_w("val")))
        except (AttributeError, TypeError, ValueError):
            continue
        if 0 <= index < len(entries):
            return entries[index]
    return entries[0] if entries else None


def _field(fldchar, fields):
    """The segments that the `fldChar` of a legacy form field adds. A checkbox gives its state where
    it begins. A drop-down gives its choice where it ends, if no text came in between: Word may
    write the choice as an index and nothing else. `fields` holds, for each field open, its choice
    (None for any field but a drop-down) and whether text has come since it began."""
    kind = fldchar.get(_w("fldCharType"))
    if kind == "begin":
        fields.append([_choice(fldchar), False])
        state = _checkbox(fldchar)
        if state:
            yield Marker("checkbox", state)
    elif kind == "end" and fields:
        choice, has_text = fields.pop()
        if choice is not None and not has_text:
            yield Marker("dropdown", choice)


def _own_charts(drawing):
    """The charts of a drawing that are its own: not those of a text box in it, which belong to the
    paragraphs of the box."""
    for chart in drawing.iter(*_CHARTS):
        for ancestor in chart.iterancestors():
            if ancestor is drawing:
                yield chart
                break
            if ancestor.tag == _TXBX:
                break


def _text_came(fields):
    for field in fields:
        field[1] = True


def segments(p):
    """What a paragraph `w:p` holds, in order, for showing it: `Text`, `Revision` (with its own
    segments) and `Marker`. What is in a deleted or moved-away revision is kept, since a reader wants
    to show it; `pieces` leaves it out. Nothing of a paragraph inside this one, in a text box."""
    return list(_segments(p, False, []))


def _segments(element, gone, fields):
    for child in element:
        tag = child.tag
        if tag == _T or (gone and tag == _DELTEXT):
            if child.text:
                _text_came(fields)
                yield Text(child, child.text)
        elif tag in _CHARACTERS:
            _text_came(fields)
            yield Text(child, _CHARACTERS[tag])
        elif tag in _REVISIONS:
            kind = _REVISIONS[tag]
            yield Revision(kind, child, list(_segments(child, gone or kind in GONE, fields)))
        elif tag in _MARKERS:
            yield Marker(_MARKERS[tag], child.get(_w("id")))
        elif tag == _FLDCHAR:
            yield from _field(child, fields)
        elif tag == _OMATH:
            yield Marker("equation", "".join(t.text or "" for t in child.iter(_MATH_T, _T)))
        elif tag == _SYM:
            yield Marker("symbol", f"{child.get(_w('font'), '')} {child.get(_w('char'), '')}".strip())
        elif tag == _DRAWING:
            for chart in _own_charts(child):
                yield Marker("chart", chart.get(_REL_ID))
        elif tag not in _NOT_TEXT:
            yield from _segments(child, gone, fields)


def pieces(p):
    """The visible text of a paragraph `w:p`, in order, as a list of `(element, text)`: the `w:t`,
    `w:tab`, `w:br`, `w:cr`, `w:noBreakHyphen` or `w:ptab` that gives these characters, and the
    characters. A pending insertion is visible and a pending deletion is not. The text of a
    paragraph inside this one, in a text box, is not here: that paragraph has its own pieces."""
    return list(_visible(segments(p)))


def _visible(segs):
    for seg in segs:
        if isinstance(seg, Text):
            yield seg
        elif isinstance(seg, Revision) and seg.kind not in GONE:
            yield from _visible(seg.segments)


def text(p):
    """The text of a paragraph: its pieces joined, exactly."""
    return "".join(s for _, s in pieces(p))


PARAGRAPH_MARK = "paragraph mark"


def mark_changes(p):
    """The tracked changes that the mark of the paragraph `p` is, as `Revision`s that each hold one
    `Marker` of the kind `PARAGRAPH_MARK`. A mark that is inserted cuts a paragraph in two; one that is
    deleted joins it to the next. They are not in `segments`, because a mark is not text: `pieces` and
    `text` are what they would be without them."""
    mark = p.find(f"{_w('pPr')}/{_w('rPr')}")
    return [
        Revision(_REVISIONS[change.tag], change, [Marker(PARAGRAPH_MARK, "")])
        for change in (mark if mark is not None else ())
        if change.tag in _REVISIONS
    ]


def row_change(tr):
    """The tracked change on a table row itself, from `w:trPr/w:ins` or `w:trPr/w:del`, as a
    `Revision` with no segments, or None. Word marks a whole inserted or deleted row here, and may
    leave the text in its cells unmarked."""
    props = tr.find(_w("trPr"))
    if props is not None:
        for change in props:
            if change.tag in _REVISIONS:
                return Revision(_REVISIONS[change.tag], change, [])
    return None


Comment = namedtuple("Comment", "author text")


def comments(doc):
    """The comments of a Word document as `{id: Comment}`, with the text of each on one line."""
    found = {}
    for link in doc.relationships(doc.main).values() if doc.main else ():
        if link.kind == "comments" and not link.external and link.target in doc:
            for comment in doc.xml(link.target):
                if comment.tag == _w("comment"):
                    texts = [t.strip() for t in map(text, paragraphs(comment))]
                    found[comment.get(_w("id"))] = Comment(
                        comment.get(_w("author"), ""), " ".join(t for t in texts if t)
                    )
    return found


# Changes of formatting that are tracked: shown by Word, and not by `read_document`.
_FORMAT_CHANGES = {
    _w(name)
    for name in (
        "rPrChange", "pPrChange", "sectPrChange", "tblPrChange", "tblPrExChange",
        "trPrChange", "tcPrChange", "tblGridChange", "numberingChange",
    )
}


def format_authors(root):
    """The author of each tracked change of formatting that a part holds, in the order of the part."""
    return [element.get(_w("author"), "") for element in root.iter() if element.tag in _FORMAT_CHANGES]


def format_changes(root):
    """How many tracked changes of formatting a part holds."""
    return len(format_authors(root))
