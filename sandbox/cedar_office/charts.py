"""What a chart holds, read from the XML of the chart part: the same in a PowerPoint presentation and
in a Word document.

python-pptx reads a chart through the kind of its plot, and raises on the kinds it does not know: a
3D bar or pie, a stock chart, a surface chart. Here every element of the plot area that holds series
is read the same way, whatever it is called: the name of each series, its categories or its x values,
its values or its y values, and the sizes of its bubbles, as the chart stored them in its caches.
An extended chart (waterfall, treemap, box and whisker…) is only named: its numbers are not read.
"""

import re
from collections import namedtuple
from functools import partial

from .archive import OfficeError
from .namespaces import A, C, CX, qualified

# How many points a series can have: a whole column of an Excel sheet. The number of points and the
# position of each are in the file, and a list as long as a file says it is would fill the memory.
MAX_POINTS = 1_048_576
# And all the lists of a chart together, so that many series can't make up for each being in bounds.
MAX_TOTAL = 4 * MAX_POINTS

_c = partial(qualified, C)


Series = namedtuple("Series", "name categories x values sizes")
Series.__doc__ = """A series of a chart: its `name`, and lists as long as it has points. Of a chart by
category, `categories` and `values`; of a scatter or bubble chart, `x`, `values` (the y) and `sizes`."""

Chart = namedtuple("Chart", "kind title series problem")
Chart.__doc__ = """A chart: its `kind` ("column clustered", "3D pie", "scatter"…), its `title` ("" if it
has none), and its `series`. If its numbers could not be read (they are out of bounds), `series` is
empty and `problem` says why; it is "" otherwise."""

_CACHES = ("strCache", "numCache", "multiLvlStrCache", "strLit", "numLit")


class _Budget:
    """What is left of the points that all the lists of a chart may have."""

    def __init__(self, left):
        self.left = left

    def spend(self, points):
        self.left -= points
        if self.left < 0:
            raise OfficeError(f"the series of a chart have more than {MAX_TOTAL} points between them")


def _words(name):
    """"boxWhisker" as "box whisker"."""
    return re.sub(r"(?<=[a-z])(?=[A-Z])", " ", name).lower()


def _title(element):
    """What a title says, which is in runs of text, or "" if the chart has none (`element` is None)."""
    if element is None:
        return ""
    return "".join(t.text or "" for t in element.iter(qualified(A, "t"))).strip()


def _extended(root):
    """An extended chart: its kind, from the layout of its series, and its title. Its numbers are not
    read."""
    title = _title(root.find(f".//{qualified(CX, 'title')}"))
    series = root.find(f".//{qualified(CX, 'series')}")
    kind = _words(series.get("layoutId", "")) if series is not None else ""
    return Chart(kind or "extended chart", title, [], "it is an extended chart, which is not read")


def read_chart(root):
    """The chart that the root `c:chartSpace` (or `cx:chartSpace`, for an extended chart) holds. Its
    kind and title are read in any case; its numbers are read if they are in bounds."""
    if root.tag == qualified(CX, "chartSpace"):
        return _extended(root)
    title = _title(root.find(f"{_c('chart')}/{_c('title')}"))
    kinds, found = [], []
    area = root.find(f"{_c('chart')}/{_c('plotArea')}")
    for plot in area if area is not None else ():
        sers = plot.findall(_c("ser"))
        if sers:
            kinds.append(_kind(plot))
            found += sers
    kind = " + ".join(dict.fromkeys(kinds)) or "chart"
    budget = _Budget(MAX_TOTAL)
    date1904 = _date1904(root)
    try:
        series = [_series(ser, budget, date1904) for ser in found]
        _hold_table(series)
        return Chart(kind, title, series, "")
    except OfficeError as e:
        return Chart(kind, title, [], str(e))


def _hold_table(series):
    """A chart by category is shown as a table with a column for each series and a row for each point of
    the longest list, which is many more cells than the points the series hold when one is long and many
    are short: the table is bound as the points are. (A scatter or bubble chart has a row for each
    point, which the points bound.)"""
    if any(s.x for s in series):
        return
    rows = max((len(points) for s in series for points in (s.categories, s.values)), default=0)
    if rows * len(series) > MAX_TOTAL:
        raise OfficeError(
            f"a chart of {len(series)} series of up to {rows} points would make a table of more than "
            f"{MAX_TOTAL} cells"
        )


Description = namedtuple("Description", "mark rows problem")
Description.__doc__ = """A chart as a reader shows it: its `mark`, `[chart: column clustered, "Sales"]`, which says so
if its numbers could not be read or are not in the file; its numbers as the `rows` of a table, the header
row first (none if it has none to show); and the `problem` that kept its numbers from being read, "" if
there was none."""


def describe(root):
    """A chart as a reader shows it, from the root `c:chartSpace` (or `cx:chartSpace`) of its part."""
    chart = read_chart(root)
    rows = _rows(chart)
    without = ""
    if chart.problem:
        without = ", its numbers could not be read"
    elif chart.series and not rows:
        without = ", its numbers are not saved with it"
    mark = f"[chart: {chart.kind}" + (f', "{chart.title}"' if chart.title else "") + without + "]"
    return Description(mark, rows, chart.problem)


def _shown(points, i):
    """Point `i`, a number as Excel shows it: it stores 8.2 it calculated as 8.200000000000001."""
    value = points[i] if i < len(points) else None
    return float(f"{value:.15g}") if isinstance(value, float) else value


def _rows(chart):
    """The numbers of a chart as the rows of a table. A chart by category has a series to a column and
    a category to a row; a scatter or bubble chart has a row for each point. None for a chart whose series
    hold nothing: a program such as openpyxl writes only which cells they come from."""
    if not any(s.name or s.categories or s.values for s in chart.series):
        return []
    if any(s.x for s in chart.series):
        sized = any(s.sizes for s in chart.series)
        rows = [["series", "x", "y"] + (["size"] if sized else [])]
        for s in chart.series:
            # A series of a combined chart may be by category (a column next to a scatter): its
            # categories stand in for its x, so they are shown and not dropped as an empty x.
            axis = s.x or s.categories
            for i in range(len(s.values)):
                size = [_shown(s.sizes, i)] if sized else []
                rows.append([s.name, _shown(axis, i), _shown(s.values, i)] + size)
        return rows
    categories = next((s.categories for s in chart.series if s.categories), [])
    rows = [[""] + [s.name for s in chart.series]]
    for i in range(max([len(categories), *(len(s.values) for s in chart.series)])):
        category = categories[i] if i < len(categories) else str(i + 1)
        rows.append([category] + [_shown(s.values, i) for s in chart.series])
    return rows


def _kind(plot):
    """"column clustered", "3D pie", "scatter"…: the name of the plot, with what makes it of a kind."""
    name = plot.tag.rsplit("}", 1)[-1].removesuffix("Chart")
    three_d = name.endswith("3D")
    name = name.removesuffix("3D")
    if name == "bar":
        direction = plot.find(_c("barDir"))
        name = "column" if direction is not None and direction.get("val") == "col" else "bar"
    name = _words(name)
    grouping = plot.find(_c("grouping"))
    if grouping is not None and grouping.get("val") in ("clustered", "stacked", "percentStacked"):
        name += " " + _words(grouping.get("val"))
    return ("3D " if three_d else "") + name


def _series(ser, budget, date1904=False):
    def values(tag, *more):
        for t in (tag, *more):
            found = ser.find(_c(t))
            if found is not None:
                return _points(found, budget, date1904)
        return []

    name = _points(ser.find(_c("tx")), budget, date1904)
    return Series(
        name[0] if name and name[0] is not None else "",
        values("cat"),
        values("xVal"),
        values("val", "yVal"),
        values("bubbleSize"),
    )


def _number(text):
    try:
        return float(text)
    except (TypeError, ValueError):
        return text


def _date1904(root):
    """Whether the workbook behind the chart counts dates from 1904, as `c:date1904` says."""
    element = root.find(_c("date1904"))
    return element is not None and element.get("val") in ("1", "true")


def _date_format(cache):
    """Whether a numeric cache is formatted as a date, by its `c:formatCode`."""
    from openpyxl.styles.numbers import is_date_format

    code = cache.findtext(_c("formatCode"))
    return bool(code) and is_date_format(code)


def _as_date(number, date1904):
    """An Excel serial number as an ISO date (or date and time), or the number itself when it is not a
    float or falls outside the range of a date."""
    if not isinstance(number, float):
        return number
    import datetime

    from openpyxl.utils.datetime import CALENDAR_MAC_1904, CALENDAR_WINDOWS_1900, from_excel

    try:
        when = from_excel(number, CALENDAR_MAC_1904 if date1904 else CALENDAR_WINDOWS_1900)
    except (ValueError, OverflowError):
        return number
    if not isinstance(when, datetime.datetime):
        return number
    return when.date().isoformat() if when.time() == datetime.time(0, 0) else when.isoformat(sep=" ")


def _within(value, high, what):
    """`value`, from the file, as a number from 0 to `high`; OfficeError if it is not one."""
    try:
        number = int(value)
    except (TypeError, ValueError):
        number = -1
    if not 0 <= number <= high:
        raise OfficeError(f"{what.format(repr(value))}, which is not between 0 and {high}")
    return number


def _count(cache):
    """How many points a cache says it has."""
    count = cache.find(_c("ptCount"))
    return _within(count.get("val"), MAX_POINTS, "a chart has {} points") if count is not None else 0


def _position(point):
    """Where a point of a cache is, from 0."""
    return _within(point.get("idx"), MAX_POINTS - 1, "a point of a chart has the position {}")


def _points(element, budget, date1904=False):
    """What a `c:tx`, `c:cat`, `c:val`, `c:xVal`, `c:yVal` or `c:bubbleSize` holds, point by point.
    It is read from the cache, which is what the chart shows; a point it has none of is None. A
    chart that counts more points than it has gets the empty ones at the end, as Excel shows them.
    Numbers that the cache formats as dates are shown as ISO dates, not Excel serial numbers."""
    if element is None:
        return []
    cache = next(element.iter(*(_c(name) for name in _CACHES)), None)
    if cache is None:
        value = element.find(_c("v"))
        return [value.text] if value is not None else []
    size = _count(cache)
    if cache.tag == _c("multiLvlStrCache"):
        # `_labels` makes a list of `size` labels for each level.
        budget.spend(size * max(1, len(cache.findall(_c("lvl")))))
        return _labels(cache, size)
    numbers = cache.tag in (_c("numCache"), _c("numLit"))
    as_date = numbers and _date_format(cache)
    found = {}
    for point in cache.findall(_c("pt")):
        value = point.find(_c("v"))
        text = value.text if value is not None else None
        if numbers and text is not None:
            number = _number(text)
            found[_position(point)] = _as_date(number, date1904) if as_date else number
        else:
            found[_position(point)] = text
    length = max([size, *(i + 1 for i in found)])
    budget.spend(length)
    return [found.get(i) for i in range(length)]


def _labels(cache, size):
    """The categories on several levels, each as its labels from the outermost level in, joined: a
    level has a label at the first point of each group only."""
    levels = []
    for lvl in cache.findall(_c("lvl")):
        levels.append({_position(p): p.findtext(_c("v")) for p in lvl.findall(_c("pt"))})
    filled = []
    for level in reversed(levels):  # the first level is the innermost
        label, column = None, []
        for i in range(size):
            label = level.get(i, label)
            column.append(label)
        filled.append(column)
    return [" > ".join(column[i] for column in filled if column[i]) for i in range(size)]
