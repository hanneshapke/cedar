"""The formulas of an Excel workbook, found in the XML of its sheets.

openpyxl gives a cell either its formula or the value Excel stored with it, never both, and it can't
say that a formula was never calculated: a program that writes a workbook without calculating leaves
the cell with no `<v>`, or with an empty one (openpyxl writes `<v></v>`), which reads as an empty
cell. The sheets are read here, as a stream, for what the formulas are and whether each has a value.
"""

import re
from collections import namedtuple
from functools import partial

from openpyxl.formula.translate import Translator
from openpyxl.utils import get_column_letter

from .archive import OfficeError
from .namespaces import C, CX, R, S, qualified

_x = partial(qualified, S)
_REL_ID = qualified(R, "id")
_CHARTS = (qualified(C, "chart"), qualified(CX, "chart"))


def _sheet_links(doc):
    """The sheets of a workbook as `(name, link)`, in the order of the workbook, `link` being the
    relationship that leads to the part of the sheet."""
    book = doc.main
    if book is None:
        raise OfficeError(f"{doc.path} is not an Excel workbook: it has no main part")
    links = doc.relationships(book)
    for sheet in doc.xml(book).iter(_x("sheet")):
        link = links.get(sheet.get(_REL_ID))
        if link is not None and not link.external and link.target in doc:
            yield sheet.get("name"), link


def sheets(doc):
    """The sheets of a workbook as `[(name, part)]`, in the order of the workbook."""
    return [(name, link.target) for name, link in _sheet_links(doc)]


def chart_sheets(doc):
    """The sheets of a workbook that are chart sheets, as `[(name, part)]`, in the order of the workbook.
    A chart sheet holds a chart and no cell: Excel makes one with Move Chart → New sheet."""
    return [(name, link.target) for name, link in _sheet_links(doc) if link.kind == "chartsheet"]


def chart_parts(doc, part):
    """The charts that the chart sheet in `part` draws, in the order of its drawing, as the name of the part
    of each, or None for one that the file draws and has no part for. The sheet leads to its drawing, and
    the drawing to each of its charts."""
    found = []
    links = doc.relationships(part)
    for drawing in doc.xml(part).iter(_x("drawing")):
        link = links.get(drawing.get(_REL_ID))
        if link is None or link.external or link.target not in doc:
            found.append(None)
            continue
        drawn = doc.relationships(link.target)
        for chart in doc.xml(link.target).iter(*_CHARTS):
            to = drawn.get(chart.get(_REL_ID))
            found.append(to.target if to is not None and not to.external and to.target in doc else None)
    return found


Formula = namedtuple("Formula", "row column text has_value")
Formula.__doc__ = """A formula of a sheet: where it is (1-based `row` and `column`), its `text` without the
leading `=`, and whether the cell holds a value. A formula nobody calculated holds none: it has no
`<v>`, or an empty one. An empty `<v>` is a value only in a cell of type text (`t="str"`), where it
is an empty string."""


def _has_value(cell):
    value = cell.find(_x("v"))
    return value is not None and (bool((value.text or "").strip()) or cell.get("t") == "str")


def _position(reference):
    """(row, column) of a reference such as "AB12"."""
    letters, digits = re.fullmatch(r"([A-Z]+)(\d+)", reference).groups()
    column = 0
    for letter in letters:
        column = column * 26 + ord(letter) - 64
    return int(digits), column


def formulas(doc, part, up_to=None):
    """The formulas of a sheet, in the order of the sheet, as `Formula`. If `up_to` is a row (1-based),
    the sheet is not read past the end of that row. The sheet is read as a stream, so a large one costs
    time and not memory."""
    shared = {}  # the text of each shared formula, and the cell it was written for
    row_number, column_number = 0, 0
    for row in doc.stream(part, _x("row")):
        row_number = int(row.get("r") or row_number + 1)
        column_number = 0
        for c in row.iterchildren(_x("c")):
            reference = c.get("r")
            if reference:
                _, column_number = _position(reference)
            else:
                column_number += 1
                reference = f"{get_column_letter(column_number)}{row_number}"
            f = c.find(_x("f"))
            if f is None:
                continue
            text = f.text or ""
            if f.get("t") == "shared":
                index = f.get("si")
                if text:
                    shared[index] = (text, reference)
                elif index in shared:
                    origin_text, origin = shared[index]
                    text = Translator("=" + origin_text, origin=origin).translate_formula(reference)[1:]
            yield Formula(row_number, column_number, text, _has_value(c))
        if up_to is not None and row_number >= up_to:
            return
