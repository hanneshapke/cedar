"""The ZIP container of a Word, Excel or PowerPoint document, opened with limits.

A document is somebody else's file, so nothing here trusts it. The number of parts and their size once
decompressed are limited before any part is read, as the archive declares them; then a part is only ever
inflated a block at a time and counted as it comes out, so that a part that says it is small and is not
is stopped, and not held in memory first. And XML is parsed without loading a DTD or following an
entity, so a document can't make this read a file or fetch a page.
"""

import os
import posixpath
import struct
import zipfile
import zlib
from collections import namedtuple
from urllib.parse import unquote

from lxml import etree

MiB = 2**20

# The memory the limits below were measured at: what the sandbox has unless an admin gives it more.
# When the container is given more, the memory-bound limits scale up in proportion, so a larger
# sandbox reads larger files, and raising its memory is enough to lift them.
BASE_MEMORY = 512 * MiB


def _container_memory(paths=("/sys/fs/cgroup/memory.max", "/sys/fs/cgroup/memory/memory.limit_in_bytes")):
    """The container's memory limit in bytes, read from its cgroup (v2 then v1), or None when it is
    unknown or unlimited (as on a developer's machine, which has no such cgroup file)."""
    for path in paths:
        try:
            with open(path) as f:
                text = f.read().strip()
        except OSError:
            continue
        if text == "max":
            return None
        try:
            value = int(text)
        except ValueError:
            continue
        return None if value >= 2**62 else value  # cgroup v1 uses a huge sentinel for "unlimited"
    return None


def _scale():
    """How much to lift the memory-bound limits by: the container's memory over what they were
    measured at, and never below 1 (less memory is not made to read smaller than the measured sizes)."""
    limit = _container_memory()
    return max(1.0, limit / BASE_MEMORY) if limit else 1.0


FACTOR = _scale()


def scaled(size):
    """`size` lifted by `FACTOR` (the container's memory over `BASE_MEMORY`), to the nearest byte."""
    return int(size * FACTOR)


# A real document has a few hundred parts at most; a presentation of a thousand slides with pictures,
# a few thousand.
MAX_ENTRIES = 10_000
# The parts' sizes added up once decompressed, as the archive declares them, for a file of any kind. A
# zip file can say that a megabyte expands to gigabytes, so refusing on that number stops a bomb before
# anything is read; and a part is never inflated past the size it declares (see `Archive._blocks`).
MAX_UNPACKED = scaled(1024 * MiB)
# How many bytes are inflated, and read from the file, at a time.
CHUNK = MiB

Limits = namedtuple("Limits", "unpacked xml")
Limits.__doc__ = """What the sandbox can hold of a kind of document. `unpacked` is all its parts together once
decompressed. `xml` is the XML that is read whole: in a Word document the parts that hold its text, in
a presentation every XML part, in a workbook all but its sheets, which are read as a stream. It is also
the largest part that `Archive.read` gives."""

# Measured by reading documents of growing size with `--memory 512m`, which is what the sandbox has
# unless an admin gives it more, as the peak memory of `cedar-read-document`:
# - Word: the parts that hold text are parsed, and take 12 times their size (24 MiB: 306 MiB; 30 MiB:
#   372 MiB). The pictures are never read, so they do not count.
# - Excel: openpyxl keeps the strings and the styles, at 2.5 times their size (50 MiB: 172 MiB), and
#   reads a sheet as a stream.
# - PowerPoint: python-pptx reads every part whole, 3.4 times the size of what is not XML (140 MiB of
#   pictures: 473 MiB, 200 MiB: killed) and 11 times that of the XML (32 MiB of slides: 424 MiB).
LIMITS = {
    "docx": Limits(MAX_UNPACKED, scaled(16 * MiB)),
    "xlsx": Limits(MAX_UNPACKED, scaled(64 * MiB)),
    "pptx": Limits(scaled(100 * MiB), scaled(8 * MiB)),
}
# For what is not known to be one of them yet.
DEFAULT = Limits(MAX_UNPACKED, scaled(16 * MiB))

# What zipfile and zlib raise when the bytes of a part don't add up.
DAMAGED = (zipfile.BadZipFile, zlib.error, EOFError)

# Strict Open XML, a format Word and Excel offer when saving, writes its namespaces and its types of
# link differently from the ordinary one, which every reader here is written for. It is rare, and
# translating the namespaces would take more code than reading it is worth: it is refused. It is
# told by the type of the link from the package to its main part.
STRICT = "http://purl.oclc.org/ooxml/"
STRICT_NAMES = {
    "docx": "Word document (.docx)",
    "xlsx": "Excel workbook (.xlsx)",
    "pptx": "PowerPoint presentation (.pptx)",
}

# The usual name of the main part of each kind of document. It is `_rels/.rels` that says which part
# is the main one, whatever its name.
KIND_OF_MAIN = {"word/document.xml": "docx", "xl/workbook.xml": "xlsx", "ppt/presentation.xml": "pptx"}

# What every reader of a part is given to parse it with: nothing is loaded from outside it.
PARSING = {
    "resolve_entities": False,
    "no_network": True,
    "load_dtd": False,
    "dtd_validation": False,
    "huge_tree": False,
}


class OfficeError(Exception):
    """A document that can't be used. The message says why and what to do; the commands print it as is."""


_DTD = "{where} declares a DTD, which an Office document never does; it is probably not one"


def mib(size):
    """`size` bytes as whole mebibytes, rounded up, so that a size over a limit never reads as the limit."""
    return f"{-(-size // MiB)} MiB"


def parse_xml(data, where="the XML"):
    """The root element of the XML in `data` (bytes). Nothing outside `data` is read: an entity is
    left as it is, and a DTD, which an Office document never has, is refused."""
    parser = etree.XMLParser(collect_ids=False, **PARSING)
    try:
        root = etree.fromstring(data, parser)
    except etree.XMLSyntaxError as e:
        raise OfficeError(f"{where} is not valid XML ({e})") from e
    if root.getroottree().docinfo.doctype:
        raise OfficeError(_DTD.format(where=where))
    return root


def _fold(name):
    """A part name as a package compares it: with no difference between capitals and small letters, and
    a character written as % and two digits the same as the character."""
    return unquote(name).casefold()


def _is_xml(name):
    return _fold(name).endswith((".xml", ".rels"))


class Relationship(namedtuple("Relationship", "type target external")):
    """A link from a part to another part, or to an address. `type` is the long name Office gives
    the kind of link, `target` the name of the part it leads to, or the address when `external`."""

    @property
    def kind(self):
        """The last word of `type`: "header", "footer", "footnotes", "hyperlink"…"""
        return self.type.rsplit("/", 1)[-1]


class Archive:
    """A document opened for reading."""

    def __init__(self, path):
        self.path = os.fspath(path)
        try:
            archive = zipfile.ZipFile(self.path)
        except zipfile.BadZipFile as e:
            raise OfficeError(
                f"{self.path} is not an Office document: it is not a zip archive, or it is damaged"
            ) from e
        try:
            self._zip = archive
            self._infos = archive.infolist()
            if len(self._infos) > MAX_ENTRIES:
                raise OfficeError(
                    f"{self.path} has {len(self._infos)} parts, more than the {MAX_ENTRIES} cedar reads; "
                    "a real document has far fewer, so this file is probably not one"
                )
            self._index, self._folded = {}, {}
            for info in self._infos:
                self._name(info.filename)
                self._index[info.filename] = info
            unpacked = sum(info.file_size for info in self._infos)
            if unpacked > MAX_UNPACKED:
                raise self._too_large(unpacked, MAX_UNPACKED)
            self._limits, self._links, self._types = DEFAULT, {}, None
            self._main = self._find_main()
            self._kind = self._find_kind()
            self._refuse_strict()
            self._limits = LIMITS.get(self._kind, DEFAULT)
            self._refuse_too_large(unpacked)
        except BaseException:
            archive.close()
            raise

    def _name(self, name):
        """Notes the name of a part, and refuses a second part of the same name: a reader could see
        either, and which one Word would is not something to guess."""
        key = _fold(name)
        if key in self._folded:
            other = self._folded[key]
            who = f"called {name}" if other == name else f"with the same name, {other} and {name}"
            raise OfficeError(
                f"{self.path} has two parts {who}; a real document names each part once, "
                "so this file is probably not one"
            )
        self._folded[key] = name

    def _too_large(self, unpacked, limit):
        return OfficeError(
            f"{self.path} is {mib(unpacked)} once decompressed, more than the {mib(limit)} cedar reads; "
            "save a smaller copy (fewer pictures, rows or sheets) and try again"
        )

    def _refuse_too_large(self, unpacked):
        """What the sandbox can hold of this kind of document, which the library that reads it keeps in
        memory in many times the size of the parts."""
        limits = self._limits
        if unpacked > limits.unpacked:
            raise self._too_large(unpacked, limits.unpacked)
        if self._kind in ("xlsx", "pptx"):
            # A sheet is read as a stream, and a workbook has much more of it than of anything else.
            def counts(name):
                if not _is_xml(name):
                    return False
                if self._kind == "xlsx":
                    folded = _fold(name)
                    # openpyxl in read-only mode loads neither the sheets (read as a stream) nor the
                    # pivot caches or calcChain, so their size is never held in memory and must not count.
                    if (folded.startswith("xl/worksheets/") or folded.startswith("xl/pivotcache/")
                            or folded == "xl/calcchain.xml"):
                        return False
                return True

            xml = sum(info.file_size for info in self._infos if counts(info.filename))
            if xml > limits.xml:
                apart = " apart from its sheets" if self._kind == "xlsx" else ""
                a = "an Excel workbook" if self._kind == "xlsx" else "a PowerPoint presentation"
                raise OfficeError(
                    f"{self.path} has {mib(xml)} of XML{apart}, more than the {mib(limits.xml)} cedar reads of {a}; "
                    "save a smaller copy and try again"
                )

    def _refuse_strict(self):
        for link in self.relationships("").values():
            if link.kind == "officeDocument" and link.type.startswith(STRICT):
                what = STRICT_NAMES.get(self._kind, "Office document (.docx, .xlsx or .pptx)")
                raise OfficeError(
                    f"{self.path} is saved as Strict Open XML, which cedar can't read; "
                    f"save it again as an ordinary {what}"
                )

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()

    def close(self):
        self._zip.close()

    def _resolve(self, name):
        """The name that the archive gives the part that `name` names, or None if it has none."""
        return name if name in self._index else self._folded.get(_fold(name))

    def __contains__(self, name):
        return self._resolve(name) is not None

    @property
    def names(self):
        """The names of the parts, in the order of the archive."""
        return [info.filename for info in self._infos]

    @property
    def limits(self):
        """What the sandbox can hold of this kind of document, as `Limits`."""
        return self._limits

    def size(self, name):
        """How many bytes a part is once decompressed. The archive says so, and `read` and `open` stop
        with an error at any part that is not that size."""
        return self._info(name).file_size

    @property
    def main(self):
        """The name of the main part: the one `_rels/.rels` calls the office document, which Word on the
        web names `word/document2.xml`; failing that, the part with the usual name of a Word, Excel or
        PowerPoint document. None for a zip file that has neither."""
        return self._main

    def _find_main(self):
        for link in self.relationships("").values():
            if link.kind == "officeDocument" and not link.external and link.target in self:
                return link.target
        return next((self._resolve(name) for name in KIND_OF_MAIN if name in self), None)

    @property
    def kind(self):
        """"docx", "xlsx" or "pptx" by the content type of the main part, or by its usual name when
        the content type does not say; None for any other zip file."""
        return self._kind

    def _find_kind(self):
        main = self._main
        if main is None:
            return None
        content_type = self._content_type(main)
        for kind, words in (("docx", ("wordprocessingml", "ms-word")), ("xlsx", ("spreadsheetml", "ms-excel")),
                            ("pptx", ("presentationml", "ms-powerpoint"))):
            if any(word in content_type for word in words):
                return kind
        return KIND_OF_MAIN.get(_fold(main))

    def _content_type(self, part):
        """What `[Content_Types].xml` says the content type of a part is, or "" if it says none."""
        if self._types is None:
            self._types = {}
            if "[Content_Types].xml" in self:
                for override in self.xml("[Content_Types].xml"):
                    if not isinstance(override.tag, str):  # skip comments and processing instructions
                        continue
                    self._types[_fold(override.get("PartName", ""))] = override.get("ContentType", "")
        return self._types.get(_fold("/" + part), "")

    def _info(self, name):
        found = self._resolve(name)
        if found is None:
            raise OfficeError(f"{self.path} has no part {name}")
        return self._index[found]

    def _blocks(self, info):
        """The bytes of a part, in blocks of at most `CHUNK`, as the archive really inflates them and not as
        it says they inflate. A part that holds more than the size it declares is stopped there, the
        block that went over it being the most that was held; one that holds less, or whose checksum is
        not the one it declares, is refused at the end. The archive says what is in the central
        directory, and is no more to be trusted than the part."""
        name, declared = info.filename, info.file_size
        if info.flag_bits & 0x1:
            raise OfficeError(f"{name} in {self.path} is encrypted, which no part of an Office document is")
        if info.compress_type not in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED):
            raise OfficeError(f"{name} in {self.path} is compressed in a way that no Office document is")
        produced, checksum = 0, 0
        try:
            with open(self.path, "rb") as source:
                source.seek(info.header_offset)
                header = source.read(30)
                if len(header) < 30 or header[:4] != b"PK\x03\x04":
                    raise OfficeError(f"{self.path} is damaged: nothing is where it says {name} is")
                lengths = struct.unpack("<HH", header[26:30])
                source.seek(sum(lengths), os.SEEK_CUR)
                raw = _raw_blocks(source, info.compress_size)
                for block in _inflated(raw) if info.compress_type == zipfile.ZIP_DEFLATED else raw:
                    produced += len(block)
                    if produced > declared:
                        raise OfficeError(
                            f"{name} in {self.path} holds more than the {declared} bytes its archive says it does; "
                            "the file is damaged, or it is not a real document"
                        )
                    checksum = zlib.crc32(block, checksum)
                    yield block
        except DAMAGED + (OSError,) as e:
            raise OfficeError(f"{self.path} is damaged: {e}") from e
        if produced != declared:
            raise OfficeError(
                f"{name} in {self.path} holds {produced} bytes, not the {declared} its archive says; "
                "the file is damaged, or it is not a real document"
            )
        if checksum != info.CRC:
            raise OfficeError(f"{self.path} is damaged: Bad CRC-32 for file {name!r}")

    def read(self, name):
        """The bytes of a part."""
        info = self._info(name)
        if info.file_size > self._limits.xml:
            raise OfficeError(
                f"{name} in {self.path} is {mib(info.file_size)}, "
                f"more than the {mib(self._limits.xml)} cedar reads at once"
            )
        return b"".join(self._blocks(info))

    def xml(self, name):
        """The root element of a part that holds XML, parsed by `parse_xml`."""
        return parse_xml(self.read(name), f"{name} in {self.path}")

    def open(self, name):
        """A part to read as a stream, for one too big to read at once (a sheet of many rows):
        `with doc.open(name) as source`. It is read a block at a time, and stopped like `read` is."""
        return _Part(self._blocks(self._info(name)))

    def stream(self, name, tag):
        """The elements called `tag` of a part that holds XML, one at a time as the part is read, for a
        part too big to hold in memory (a sheet of many rows). An element is dropped when the next is
        asked for, so read what is needed of it before going on."""
        where = f"{name} in {self.path}"
        with self.open(name) as source:
            try:
                first = True
                for _, element in etree.iterparse(source, events=("end",), tag=tag, **PARSING):
                    if first and element.getroottree().docinfo.doctype:
                        raise OfficeError(_DTD.format(where=where))
                    first = False
                    yield element
                    element.clear()
                    while element.getprevious() is not None:
                        del element.getparent()[0]
            except etree.XMLSyntaxError as e:
                raise OfficeError(f"{where} is not valid XML ({e})") from e

    def verify(self):
        """Inflates every part, a block at a time, to see that each is as large as the archive says and
        holds what its checksum says. For a file that a library is going to open itself (openpyxl,
        python-pptx), and would inflate a part whole, whatever its size is: the sizes are what the limits
        were checked against, so a file that lies about them is refused before the library has it."""
        for info in self._infos:
            for _ in self._blocks(info):
                pass

    def relationships(self, part):
        """The links `part` declares, as `{id: Relationship}`; none if it declares none. The target
        of a link inside the archive is the name of a part, as the archive writes it, whether the file
        wrote it relative to `part` or from the root, and whatever its case."""
        if part not in self._links:
            self._links[part] = self._read_links(part)
        return dict(self._links[part])

    def _read_links(self, part):
        folder, base = posixpath.split(part)
        declared = posixpath.join(folder, "_rels", base + ".rels")
        if declared not in self:
            return {}
        links = {}
        for link in self.xml(declared):
            if not isinstance(link.tag, str):
                continue
            target = link.get("Target", "")
            external = link.get("TargetMode") == "External"
            if not external:
                target = posixpath.normpath(target[1:] if target.startswith("/") else posixpath.join(folder, target))
                target = self._resolve(target) or target
            links[link.get("Id")] = Relationship(link.get("Type", ""), target, external)
        return links


def _raw_blocks(source, size):
    """`size` bytes of an open file, in blocks."""
    while size > 0:
        block = source.read(min(CHUNK, size))
        if not block:
            raise EOFError("the file ends inside a part")
        size -= len(block)
        yield block


def _inflated(blocks):
    """What deflated `blocks` inflate to, in blocks of at most `CHUNK` bytes: a block of input that
    expands to a gigabyte is given back a megabyte at a time. A call that fills a block can leave the
    end of a repeat to give though all its input is taken, so it is asked again until it gives nothing."""
    inflater = zlib.decompressobj(-zlib.MAX_WBITS)
    for raw in blocks:
        block = inflater.decompress(raw, CHUNK)
        while block:
            yield block
            block = inflater.decompress(inflater.unconsumed_tail, CHUNK)
        if inflater.eof:
            return


class _Part:
    """The blocks of a part as a file to read from, which is what a parser wants."""

    def __init__(self, blocks):
        self._blocks = blocks
        self._block, self._at = b"", 0

    def read(self, size=-1):
        if size is None or size < 0:
            whole = b"".join([self._block[self._at:], *self._blocks])
            self._block, self._at = b"", 0
            return whole
        pieces = []
        while size > 0:
            if self._at >= len(self._block):
                self._block, self._at = next(self._blocks, b""), 0
                if not self._block:
                    break
            piece = self._block[self._at:self._at + size]
            self._at += len(piece)
            size -= len(piece)
            pieces.append(piece)
        return b"".join(pieces)

    def close(self):
        self._blocks.close()

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()
