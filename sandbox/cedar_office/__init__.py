"""What `cedar-read-document` opens Word, Excel and PowerPoint files with: a document is a zip archive
of XML parts, opened here with limits, and its XML is read without loading a DTD or following an
entity.

    from cedar_office import Archive, OfficeError

    with Archive("contract.docx") as doc:
        root = doc.xml(doc.main)

`archive` is the container every format shares, and `charts` what a chart holds, in a presentation
and in a document alike. The other modules have one format each: `word` (the text of a document) and
`excel` (the formulas of a workbook).
"""

from .archive import Archive, OfficeError

__all__ = ["Archive", "OfficeError"]
