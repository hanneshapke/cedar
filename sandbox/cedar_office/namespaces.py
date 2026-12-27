"""The namespaces of the XML of Office documents, in one place, and the name of a tag in one of them."""

# WordprocessingML: the text of a Word document, and what marks its place in the markup (`mc:Fallback`).
W = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
MC = "http://schemas.openxmlformats.org/markup-compatibility/2006"
# Office Math: an equation.
M = "http://schemas.openxmlformats.org/officeDocument/2006/math"
# The relationships between parts, which every format has, and the one of its sheets, which Excel has.
R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
S = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
# DrawingML: a chart and what it holds, and the extended charts that Office 2016 added.
C = "http://schemas.openxmlformats.org/drawingml/2006/chart"
A = "http://schemas.openxmlformats.org/drawingml/2006/main"
CX = "http://schemas.microsoft.com/office/drawing/2014/chartex"


def qualified(namespace, name):
    """The name of the tag `name` of a namespace, as lxml writes it: `{namespace}name`."""
    return f"{{{namespace}}}{name}"
