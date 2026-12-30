//! Tests of how the real sandbox image opens and reads Word, Excel and PowerPoint files.
//! They need a running Docker daemon and the sandbox image:
//!
//!     docker build -t cedar-sandbox sandbox/
//!     cargo test --test docker_documents -- --ignored
//!
//! Set CEDAR_TEST_SANDBOX_IMAGE to use a different image. Unlike `tests/docker.rs`, nothing here
//! calls `cleanup_orphans`, which removes every cedar container and volume on the machine: each
//! test removes the one sandbox and the one workspace it made, and no other, even when an
//! assertion fails (see `Sandboxed`).
//!
//! The documents are made by the tests, small, inside the sandbox (python-docx, openpyxl and
//! python-pptx are in the image; what they can't write is written as XML).

use cedar::config::SandboxConfig;
use cedar::policy::Policy;
use cedar::sandbox::{DockerSandboxFactory, Sandbox, SandboxFactory};
use cedar::tools::{ReadDocument, RunPython, Tool, ToolContext};
use serde_json::json;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

fn config() -> SandboxConfig {
    SandboxConfig {
        openshell_bin: "openshell".into(),
        openshell_workspace: "default".into(),
        docker_bin: "docker".into(),
        image: std::env::var("CEDAR_TEST_SANDBOX_IMAGE")
            .unwrap_or_else(|_| "cedar-sandbox:latest".into()),
        policy: Policy::offline(),
        openshell_policy: Policy::offline(),
        network: "none".into(),
        memory: "512m".into(),
        cpus: "1".into(),
        tools_dir: None,
        tools_network: "none".into(),
    }
}

/// A sandbox on a workspace of its own, for one test. Its container and its volume are removed
/// when this goes out of scope, which includes the unwinding of a failed assertion: a test that
/// stops half way leaves nothing running. They are removed by the names made from this test's own
/// id, never by a filter such as `cedar-run-*`, which would also match the user's own app.
struct Sandboxed {
    id: Uuid,
    sandbox: Arc<dyn Sandbox>,
}

impl Sandboxed {
    async fn new() -> Self {
        let id = Uuid::new_v4();
        // A fresh run's workspace is named after the run.
        let sandbox = DockerSandboxFactory::new(config())
            .create(id, id)
            .await
            .expect("create sandbox (is Docker running and the image built?)");
        Self { id, sandbox }
    }

    fn ctx(&self) -> ToolContext {
        ToolContext {
            sandbox: self.sandbox.clone(),
            browser: None,
            computer: None,
            max_image_side: cedar::images::DEFAULT_MAX_SIDE,
            reads_images: false,
            timeout: Duration::from_secs(120),
            max_output: 32_768,
            model: None,
            locale: "en".into(),
            timezone: None,
            memory: None,
            records: None,
            actions: None,
            skills: None,
        }
    }
}

impl Drop for Sandboxed {
    fn drop(&mut self) {
        // The container first: Docker won't remove a volume that one still holds.
        let container = format!("cedar-run-{}", self.id);
        let volume = format!("cedar-ws-{}", self.id);
        for args in [
            ["rm", "-f", container.as_str()],
            ["volume", "rm", volume.as_str()],
        ] {
            let _ = Command::new("docker").args(args).output();
        }
    }
}

/// What `code` printed, run in the sandbox. A script that fails fails the test, so a mistake in
/// making a document is not taken for a result.
async fn python(ctx: &ToolContext, code: &str) -> String {
    let report = RunPython.call(ctx, &json!({ "code": code })).await.unwrap();
    assert!(
        !report.contains("[exit status") && !report.contains("[stderr]"),
        "{report}"
    );
    let printed = report.split("\n[files created or modified]").next();
    printed.unwrap().to_string()
}

/// What `read_document` says about `path`, as the agent reads it.
async fn read(ctx: &ToolContext, path: &str) -> Result<String, String> {
    read_with(ctx, json!({ "path": path })).await
}

/// The same for a call with other parameters, such as `formulas`.
async fn read_with(ctx: &ToolContext, input: serde_json::Value) -> Result<String, String> {
    ReadDocument
        .call(ctx, &input)
        .await
        .map_err(|e| e.to_string())
}

/// The smallest Word body the readers accept, for a document that has nothing else in it.
const EMPTY_WORD_BODY: &str = "<w:document xmlns:w='http://schemas.openxmlformats.org/wordprocessingml/2006/main'><w:body/></w:document>";

/// What the snippets that make a document by changing another start with.
const ZIP_HELPERS: &str = r#"
import zipfile

def rename_main(source, dest, old, new):
    """A copy of the document `source` in which the main part `old` is called `new`, and the part of its
    relationships, which is named after it; the package and the content types say so, as Word on the web
    writes them."""
    def links(name):
        folder, base = name.rsplit("/", 1)
        return f"{folder}/_rels/{base}.rels"
    renamed = {old: new, links(old): links(new)}
    with zipfile.ZipFile(source) as src, zipfile.ZipFile(dest, "w") as out:
        for item in src.infolist():
            data = src.read(item)
            if item.filename in ("_rels/.rels", "[Content_Types].xml"):
                data = data.replace(f"/{old}".encode(), f"/{new}".encode()).replace(f'"{old}"'.encode(), f'"{new}"'.encode())
            out.writestr(renamed.get(item.filename, item.filename), data)
"#;

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_document_with_too_many_parts_is_refused_and_the_message_says_why() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    python(
        &ctx,
        &format!(
            r#"
import zipfile
with zipfile.ZipFile("parts.docx", "w") as z:
    z.writestr("word/document.xml", "{EMPTY_WORD_BODY}")
    for i in range(10_000):
        z.writestr(f"customXml/item{{i}}.xml", "<a/>")
"#
        ),
    )
    .await;

    assert_eq!(
        read(&ctx, "parts.docx").await.unwrap_err(),
        "parts.docx has 10001 parts, more than the 10000 cedar reads; a real document has far \
         fewer, so this file is probably not one"
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_document_far_larger_once_decompressed_is_refused_whatever_its_format() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // A zip bomb in miniature: a part of 1024 MiB of zeros takes about a megabyte in the file. The
    // archive says so in its headers, and it is on that that the document is refused, unread. The
    // few bytes of the Word body put the total just over the limit, which reads as 1025 MiB.
    python(
        &ctx,
        &format!(
            r#"
import shutil, zipfile
with zipfile.ZipFile("bomb.docx", "w", zipfile.ZIP_DEFLATED, compresslevel=1) as z:
    z.writestr("word/document.xml", "{EMPTY_WORD_BODY}")
    with z.open("word/media/zeros.bin", "w") as part:
        zeros = bytes(2**20)
        for _ in range(1024):
            part.write(zeros)
for name in ("bomb.xlsx", "bomb.pptx"):
    shutil.copy("bomb.docx", name)
"#
        ),
    )
    .await;

    for name in ["bomb.docx", "bomb.xlsx", "bomb.pptx"] {
        assert_eq!(
            read(&ctx, name).await.unwrap_err(),
            format!(
                "{name} is 1025 MiB once decompressed, more than the 1024 MiB cedar reads; save a \
                 smaller copy (fewer pictures, rows or sheets) and try again"
            )
        );
    }
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_document_saved_as_strict_open_xml_is_refused_and_the_message_says_what_to_do() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // Strict Open XML writes the namespaces and the types of link differently, and reading it
    // would mean translating them all. It is told by the type of the link from the package to its
    // main part, and refused when the archive is opened, so every reader and writer refuses it.
    python(
        &ctx,
        r#"
import zipfile

strict = "http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument"
for name, main in (("strict.docx", "word/document.xml"), ("strict.xlsx", "xl/workbook.xml"), ("strict.pptx", "ppt/presentation.xml")):
    with zipfile.ZipFile(name, "w") as z:
        z.writestr("[Content_Types].xml", "<Types xmlns='http://schemas.openxmlformats.org/package/2006/content-types'/>")
        z.writestr("_rels/.rels", "<Relationships xmlns='http://schemas.openxmlformats.org/package/2006/relationships'>"
                   f"<Relationship Id='rId1' Type='{strict}' Target='{main}'/></Relationships>")
        z.writestr(main, "<root xmlns='http://purl.oclc.org/ooxml/wordprocessingml/main'/>")
"#,
    )
    .await;

    for (name, what) in [
        ("strict.docx", "Word document (.docx)"),
        ("strict.xlsx", "Excel workbook (.xlsx)"),
        ("strict.pptx", "PowerPoint presentation (.pptx)"),
    ] {
        let message = format!(
            "{name} is saved as Strict Open XML, which cedar can't read; save it again as an \
             ordinary {what}"
        );
        assert_eq!(read(&ctx, name).await.unwrap_err(), message);
        let opened = python(
            &ctx,
            &format!(
                r#"
from cedar_office import Archive, OfficeError
try:
    Archive("{name}")
except OfficeError as e:
    print(e)
"#
            ),
        )
        .await;
        assert_eq!(opened.trim(), message);
    }
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn no_external_entity_is_followed_in_a_word_a_workbook_or_a_presentation() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // Each document has an entity that names a file of the workspace and uses it where its text
    // is: in a Word body, in the strings of a workbook, in the slide of a presentation. What
    // reads them, cedar's own code or openpyxl and python-pptx, must not put the file in the answer.
    python(
        &ctx,
        &[
            PPTX_HELPERS,
            r#"
import os, zipfile

open("secret.txt", "w").write("TOP-SECRET-1234")
dtd = '<!DOCTYPE d [<!ENTITY e SYSTEM "file://' + os.getcwd() + '/secret.txt">]>'
main = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
rel = "http://schemas.openxmlformats.org/package/2006/relationships"
CT = "application/vnd.openxmlformats-officedocument.spreadsheetml."

with zipfile.ZipFile("entity.docx", "w") as z:
    z.writestr("word/document.xml", '<?xml version="1.0"?>' + dtd + '<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>&e;</w:t></w:r></w:p></w:body></w:document>')

def workbook(path, in_sheet):
    with zipfile.ZipFile(path, "w") as z:
        z.writestr("[Content_Types].xml", '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
                   '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
                   f'<Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="{CT}sheet.main+xml"/>'
                   f'<Override PartName="/xl/worksheets/sheet1.xml" ContentType="{CT}worksheet+xml"/>'
                   f'<Override PartName="/xl/sharedStrings.xml" ContentType="{CT}sharedStrings+xml"/></Types>')
        z.writestr("_rels/.rels", f'<Relationships xmlns="{rel}"><Relationship Id="rId1" Type="{R}/officeDocument" Target="xl/workbook.xml"/></Relationships>')
        z.writestr("xl/workbook.xml", f'<workbook xmlns="{main}" xmlns:r="{R}"><sheets><sheet name="S" sheetId="1" r:id="rId1"/></sheets></workbook>')
        z.writestr("xl/_rels/workbook.xml.rels", f'<Relationships xmlns="{rel}"><Relationship Id="rId1" Type="{R}/worksheet" Target="worksheets/sheet1.xml"/>'
                   f'<Relationship Id="rId2" Type="{R}/sharedStrings" Target="sharedStrings.xml"/></Relationships>')
        strings = f'<sst xmlns="{main}" count="1" uniqueCount="1"><si><t>{"plain" if in_sheet else "&e;"}</t></si></sst>'
        z.writestr("xl/sharedStrings.xml", '<?xml version="1.0"?>' + ("" if in_sheet else dtd) + strings)
        cell = '<c r="A1" t="inlineStr"><is><t>&e;</t></is></c>' if in_sheet else '<c r="A1" t="s"><v>0</v></c>'
        z.writestr("xl/worksheets/sheet1.xml", '<?xml version="1.0"?>' + (dtd if in_sheet else "")
                   + f'<worksheet xmlns="{main}"><sheetData><row r="1">{cell}</row></sheetData></worksheet>')

workbook("in_a_sheet.xlsx", True)
workbook("in_the_strings.xlsx", False)

deck, slide = title_slide("Slide")
slide.shapes.add_textbox(0, 0, 100, 100).text_frame.text = "MARK"
deck.save("plain.pptx")
with zipfile.ZipFile("plain.pptx") as source, zipfile.ZipFile("entity.pptx", "w") as out:
    for item in source.infolist():
        data = source.read(item)
        if item.filename == "ppt/slides/slide1.xml":
            data = data.decode().replace("MARK", "&e;").replace("?>", "?>" + dtd, 1).encode()
        out.writestr(item, data)
"#,
        ]
        .concat(),
    )
    .await;

    // The Word document is refused for its DTD, before anything is read of it.
    assert_eq!(
        read(&ctx, "entity.docx").await.unwrap_err(),
        "word/document.xml in entity.docx declares a DTD, which an Office document never does; it \
         is probably not one"
    );
    for name in ["in_a_sheet.xlsx", "in_the_strings.xlsx", "entity.pptx"] {
        // An answer or an error, but the file is not in it.
        let shown = match read(&ctx, name).await {
            Ok(text) | Err(text) => text,
        };
        assert!(!shown.contains("TOP-SECRET-1234"), "{name}: {shown}");
    }
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_part_is_read_as_xml_and_the_archive_says_what_kind_of_document_it_is() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    let printed = python(
        &ctx,
        r#"
import docx
from cedar_office import Archive

docx.Document().save("blank.docx")
with Archive("blank.docx") as doc:
    print(doc.kind, doc.names[0], doc.xml("word/document.xml").tag)
"#,
    )
    .await;

    assert_eq!(
        printed.trim(),
        "docx [Content_Types].xml {http://schemas.openxmlformats.org/wordprocessingml/2006/main}document"
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_part_that_declares_a_dtd_is_refused_and_no_entity_is_followed() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // The entity names a file of the workspace, and its text would end up in the paragraph.
    let printed = python(
        &ctx,
        r#"
import os, zipfile
from cedar_office import Archive, OfficeError

open("secret.txt", "w").write("TOP-SECRET-1234")
dtd = '<!DOCTYPE d [<!ENTITY x SYSTEM "file://' + os.getcwd() + '/secret.txt">]>'
body = '<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>&x;</w:t></w:r></w:p></w:body></w:document>'
with zipfile.ZipFile("entity.docx", "w") as z:
    z.writestr("word/document.xml", '<?xml version="1.0"?>' + dtd + body)
with Archive("entity.docx") as doc:
    try:
        print("read:", doc.xml("word/document.xml").xpath("string()"))
    except OfficeError as e:
        print(e)
"#,
    )
    .await;

    assert_eq!(
        printed.trim(),
        "word/document.xml in entity.docx declares a DTD, which an Office document never does; \
         it is probably not one"
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn the_main_part_is_the_one_the_package_names_and_the_kind_follows_its_content_type() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // Word on the web writes word/document2.xml. It is `_rels/.rels` that says which part is the
    // main one, and the relationships of a part are in a file named after the part. A zip file
    // with no `_rels/.rels` is told by the usual name of its main part, and any other zip file is
    // not a document.
    let printed = python(
        &ctx,
        &[
            ZIP_HELPERS,
            r#"
import docx
from cedar_office import Archive

docx.Document().save("usual.docx")
rename_main("usual.docx", "renamed.docx", "word/document.xml", "word/document2.xml")
with zipfile.ZipFile("bare.xlsx", "w") as z:
    z.writestr("xl/workbook.xml", "<workbook/>")
with zipfile.ZipFile("notes.zip", "w") as z:
    z.writestr("notes.txt", "hello")

for name in ("usual.docx", "renamed.docx", "bare.xlsx", "notes.zip"):
    with Archive(name) as doc:
        print(name, doc.kind, doc.main)
"#,
        ]
        .concat(),
    )
    .await;

    assert_eq!(
        printed,
        "usual.docx docx word/document.xml\n\
         renamed.docx docx word/document2.xml\n\
         bare.xlsx xlsx xl/workbook.xml\n\
         notes.zip None None\n"
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_part_that_holds_more_or_less_than_its_archive_says_is_refused_without_being_inflated() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // The archive says how large each part is, and a file can lie about it. `lie.docx` says that its
    // body is as small as an empty one and inflates to 300 MiB, which a reader that inflated it whole
    // would hold in memory before it saw how large it was; `short.docx` says it is larger than it is.
    let printed = python(
        &ctx,
        &format!(
            r#"
import struct, zipfile, zlib
from cedar_office import Archive, OfficeError

SMALL = "{EMPTY_WORD_BODY}".encode()

def says(path, size, crc):
    """Puts the size and the checksum that a part says it has in the central directory of `path`, where
    its only part is."""
    data = bytearray(open(path, "rb").read())
    entry = data.index(b"PK\x01\x02")
    struct.pack_into("<I", data, entry + 16, crc)
    struct.pack_into("<I", data, entry + 24, size)
    open(path, "wb").write(data)

with zipfile.ZipFile("lie.docx", "w", zipfile.ZIP_DEFLATED, compresslevel=1) as z:
    with z.open("word/document.xml", "w") as part:
        part.write(SMALL)
        zeros = bytes(2**20)
        for _ in range(300):
            part.write(zeros)
says("lie.docx", len(SMALL), zlib.crc32(SMALL))
with zipfile.ZipFile("short.docx", "w", zipfile.ZIP_DEFLATED) as z:
    z.writestr("word/document.xml", SMALL)
says("short.docx", len(SMALL) + 1000, zlib.crc32(SMALL))

for name in ("lie.docx", "short.docx"):
    with Archive(name) as doc:
        try:
            doc.read("word/document.xml")
        except OfficeError as e:
            print(e)
"#
        ),
    )
    .await;

    let size = EMPTY_WORD_BODY.len();
    assert_eq!(
        printed,
        format!(
            "word/document.xml in lie.docx holds more than the {size} bytes its archive says it \
             does; the file is damaged, or it is not a real document\n\
             word/document.xml in short.docx holds {size} bytes, not the {} its archive says; the \
             file is damaged, or it is not a real document\n",
            size + 1000
        )
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_workbook_and_a_presentation_that_lie_about_a_part_are_refused_before_their_library_reads_them(
) {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // openpyxl and python-pptx open the zip file themselves, and python-pptx reads every part of it
    // whole. A part that says it is small and inflates to 400 MiB would fill the sandbox's memory in
    // their hands, so the parts are counted, a block at a time, before they are given the file, and
    // whatever the first bytes of the file are: a byte before the zip file is skipped by the readers
    // of zip files, and hides the file from a test of its first bytes.
    let printed = python(
        &ctx,
        r#"
import openpyxl, struct, zipfile, zlib
from pptx import Presentation

def lie_about(source, dest, name, extra_mib):
    """A copy of `source` in which the part `name` holds `extra_mib` MiB of zeros more than its entry in the
    central directory says. Returns how large it says it is."""
    said = None
    with zipfile.ZipFile(source) as src, zipfile.ZipFile(dest, "w", zipfile.ZIP_DEFLATED, compresslevel=1) as out:
        for item in src.infolist():
            data = src.read(item)
            if item.filename != name:
                out.writestr(item, data)
                continue
            said = (zlib.crc32(data), len(data))
            with out.open(item.filename, "w") as part:
                part.write(data)
                zeros = bytes(2**20)
                for _ in range(extra_mib):
                    part.write(zeros)
    raw = bytearray(open(dest, "rb").read())
    entry = -1
    while True:
        entry = raw.index(b"PK\x01\x02", entry + 1)
        length = struct.unpack_from("<H", raw, entry + 28)[0]
        if bytes(raw[entry + 46:entry + 46 + length]) == name.encode():
            break
    struct.pack_into("<I", raw, entry + 16, said[0])
    struct.pack_into("<I", raw, entry + 24, said[1])
    open(dest, "wb").write(raw)
    return said[1]

openpyxl.Workbook().save("honest.xlsx")
Presentation().save("honest.pptx")
print(lie_about("honest.xlsx", "lie.xlsx", "xl/styles.xml", 400))
print(lie_about("honest.pptx", "lie.pptx", "ppt/tableStyles.xml", 400))
open("prefixed.xlsx", "wb").write(b"X" + open("lie.xlsx", "rb").read())
"#,
    )
    .await;

    let sizes: Vec<&str> = printed.lines().collect();
    for (name, part, size) in [
        ("lie.xlsx", "xl/styles.xml", sizes[0]),
        ("prefixed.xlsx", "xl/styles.xml", sizes[0]),
        ("lie.pptx", "ppt/tableStyles.xml", sizes[1]),
    ] {
        assert_eq!(
            read(&ctx, name).await.unwrap_err(),
            format!(
                "{part} in {name} holds more than the {size} bytes its archive says it does; the \
                 file is damaged, or it is not a real document"
            )
        );
    }
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn an_office_file_is_held_to_what_its_kind_can_hold() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // The part of zeros is 1024 MiB, about a megabyte in the file. python-pptx keeps a presentation
    // in memory, three times over: of 512 MiB, 100 can be the presentation.
    python(
        &ctx,
        r#"
import openpyxl, zipfile
from pptx import Presentation

def with_zeros(path, name, mib):
    """Adds to the zip file `path` a part of `mib` MiB of zeros."""
    with zipfile.ZipFile(path, "a", zipfile.ZIP_DEFLATED, compresslevel=1) as z:
        with z.open(name, "w") as part:
            zeros = bytes(2**20)
            for _ in range(mib):
                part.write(zeros)

openpyxl.Workbook().save("bomb.xlsx")
with_zeros("bomb.xlsx", "xl/media/zeros.bin", 1024)
Presentation().save("big.pptx")
with_zeros("big.pptx", "ppt/media/zeros.bin", 100)
"#,
    )
    .await;

    let refused = |name: &str, size: &str, limit: &str| {
        format!(
            "{name} is {size} once decompressed, more than the {limit} cedar reads; save a smaller \
             copy (fewer pictures, rows or sheets) and try again"
        )
    };
    assert_eq!(
        read(&ctx, "bomb.xlsx").await.unwrap_err(),
        refused("bomb.xlsx", "1025 MiB", "1024 MiB")
    );
    assert_eq!(
        read(&ctx, "big.pptx").await.unwrap_err(),
        refused("big.pptx", "101 MiB", "100 MiB")
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_part_a_few_bytes_over_a_block_of_one_repeated_byte_is_read_whole() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // A block is 1 MiB. What deflate writes for a picture that is all white, or for lines that are all
    // empty, is a repeat: where the block is full, the end of a repeat can still be to give, and a
    // part that is valid is not the size that its archive says if that is left out.
    python(
        &ctx,
        r#"
import zipfile
from pptx import Presentation

Presentation().save("deck.pptx")
with zipfile.ZipFile("deck.pptx", "a", zipfile.ZIP_DEFLATED, compresslevel=1) as z:
    z.writestr("ppt/media/white.bin", bytes(2**20 + 7))
"#,
    )
    .await;

    assert_eq!(
        read(&ctx, "deck.pptx").await.unwrap(),
        "deck.pptx: PowerPoint, 0 slides\n"
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn more_xml_than_the_sandbox_can_hold_is_refused_for_a_workbook_and_a_presentation() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // python-pptx parses every XML part, and openpyxl keeps its strings and its styles, each in many
    // times the size of the XML. The part that is added to a document that is otherwise small is a
    // bit more than 65 MiB for a workbook and 9 for a presentation, of `x` in one element. A sheet
    // is read as a stream, and is not counted.
    python(
        &ctx,
        r#"
import openpyxl, zipfile
from pptx import Presentation

def with_xml(path, name, mib):
    """Adds to the zip file `path` a part of XML that is `mib` MiB: one element and what is in it."""
    with zipfile.ZipFile(path, "a", zipfile.ZIP_DEFLATED, compresslevel=1) as z:
        z.writestr(name, "<a>" + "x" * (mib * 2**20 - 7) + "</a>")

openpyxl.Workbook().save("big.xlsx")
with_xml("big.xlsx", "xl/customXml/big.xml", 65)
Presentation().save("big.pptx")
with_xml("big.pptx", "ppt/customXml/big.xml", 9)
"#,
    )
    .await;

    assert_eq!(
        read(&ctx, "big.xlsx").await.unwrap_err(),
        "big.xlsx has 66 MiB of XML apart from its sheets, more than the 64 MiB cedar reads of an \
         Excel workbook; save a smaller copy and try again"
    );
    assert_eq!(
        read(&ctx, "big.pptx").await.unwrap_err(),
        "big.pptx has 10 MiB of XML, more than the 8 MiB cedar reads of a PowerPoint \
         presentation; save a smaller copy and try again"
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn more_text_than_the_sandbox_can_hold_is_refused_for_a_word_document() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // Word keeps the tree of every part that holds text, in about twelve times the size of the XML.
    // The notes here are a bit more than 17 MiB of paragraphs, in a document that is otherwise small.
    python(
        &ctx,
        &[
            WORD_HELPERS,
            r#"
note = '<w:footnote w:id="1">' + pxml("x" * 1000) * 17_800 + '</w:footnote>'
make_docx("big.docx", pxml("Body"), {"footnotes": note})
"#,
        ]
        .concat(),
    )
    .await;

    assert_eq!(
        read(&ctx, "big.docx").await.unwrap_err(),
        "big.docx has 18 MiB of XML in the parts that hold its text, more than the 16 MiB cedar \
         reads of a Word document; split it into smaller documents and try again"
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn two_parts_with_the_same_name_are_refused_since_a_reader_could_see_either() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // Part names do not tell capitals from small letters, so `Word/Document.xml` is the same name.
    python(
        &ctx,
        &format!(
            r#"
import warnings, zipfile
warnings.simplefilter("ignore")

body = "{EMPTY_WORD_BODY}"
with zipfile.ZipFile("same.docx", "w") as same, zipfile.ZipFile("case.docx", "w") as case:
    same.writestr("word/document.xml", body)
    same.writestr("word/document.xml", body)
    case.writestr("word/document.xml", body)
    case.writestr("Word/Document.xml", body)
"#
        ),
    )
    .await;

    assert_eq!(
        read(&ctx, "same.docx").await.unwrap_err(),
        "same.docx has two parts called word/document.xml; a real document names each part once, \
         so this file is probably not one"
    );
    assert_eq!(
        read(&ctx, "case.docx").await.unwrap_err(),
        "case.docx has two parts with the same name, word/document.xml and Word/Document.xml; a \
         real document names each part once, so this file is probably not one"
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_pdf_and_a_csv_file_are_read_where_the_image_has_no_cedar_office_and_an_office_file_says_so(
) {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // An image built before the package was added, or a custom one that lacks it: the command is
    // run with a module of that name that cannot be imported, ahead of the package.
    let printed = python(
        &ctx,
        r#"
import docx, openpyxl, os, subprocess
from pptx import Presentation
from pypdf import PdfWriter

open("t.csv", "w").write("a,b\n1,2\n")
writer = PdfWriter(); writer.add_blank_page(100, 100); writer.write("blank.pdf")
docx.Document().save("w.docx"); openpyxl.Workbook().save("w.xlsx"); Presentation().save("w.pptx")
os.makedirs("shadow", exist_ok=True)
open("shadow/cedar_office.py", "w").write('raise ImportError("no cedar_office in this image")\n')
env = dict(os.environ, PYTHONPATH=os.path.abspath("shadow"))
for name in ("t.csv", "blank.pdf", "w.docx", "w.xlsx", "w.pptx"):
    done = subprocess.run(["cedar-read-document", "--", name], env=env, capture_output=True, text=True)
    print(name, done.returncode, "|", (done.stdout.splitlines() or [""])[0], "|", done.stderr.strip().splitlines()[-1:] if done.returncode else "")
"#,
    )
    .await;

    let missing = |name: &str, what: &str| {
        format!(
            "{name} 1 |  | ['{name} is {what}, and this sandbox image is too old to read it: it has \
             no cedar_office package; use the current cedar-sandbox image, or rebuild yours from \
             sandbox/Dockerfile']\n"
        )
    };
    assert_eq!(
        printed,
        [
            "t.csv 0 | t.csv: CSV | \n".to_string(),
            "blank.pdf 0 | blank.pdf: PDF, 1 page | \n".to_string(),
            missing("w.docx", "a Word document"),
            missing("w.xlsx", "an Excel workbook"),
            missing("w.pptx", "a PowerPoint presentation"),
        ]
        .concat()
    );
}

// -- the text of a Word document ----------------------------------------------------------------

/// What the Word snippets start with: `para(xml)` is the `w:p` that has `xml` inside it, in the
/// namespaces Word writes, and `name(el)` the tag of an element without its namespace.
const WORD_HELPERS: &str = r#"
from cedar_office import word
from cedar_office.archive import parse_xml

NS = ('xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" '
      'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" '
      'xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" '
      'xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" '
      'xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
      'xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape" '
      'xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math" '
      'xmlns:v="urn:schemas-microsoft-com:vml"')

def para(inside):
    return parse_xml(f"<w:p {NS}>{inside}</w:p>".encode())

def part(root_tag, inside):
    return parse_xml(f"<w:{root_tag} {NS}>{inside}</w:{root_tag}>".encode())

def name(el):
    return el.tag.split("}")[1]

import zipfile

def make_docx(path, body, parts=None):
    """A small, complete Word file. `body` is the XML inside w:body. `parts` maps the names of other
    parts (styles, header1, footer1, footnotes, endnotes, comments) to the XML inside their root;
    each is declared in the relationships and the content types, as Word does."""
    R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/"
    CT = "application/vnd.openxmlformats-officedocument.wordprocessingml."
    root = {"styles": "styles", "header1": "hdr", "footer1": "ftr", "footnotes": "footnotes", "endnotes": "endnotes", "comments": "comments"}
    kind = {"styles": "styles", "header1": "header", "footer1": "footer", "footnotes": "footnotes", "endnotes": "endnotes", "comments": "comments"}
    overrides, links = [f'<Override PartName="/word/document.xml" ContentType="{CT}document.main+xml"/>'], []
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        for i, (part_name, inside) in enumerate((parts or {}).items(), start=1):
            overrides.append(f'<Override PartName="/word/{part_name}.xml" ContentType="{CT}{kind[part_name]}+xml"/>')
            links.append(f'<Relationship Id="rId{i}" Type="{R}{kind[part_name]}" Target="{part_name}.xml"/>')
            z.writestr(f"word/{part_name}.xml", f'<w:{root[part_name]} {NS}>{inside}</w:{root[part_name]}>')
        z.writestr("[Content_Types].xml",
                   '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
                   '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
                   '<Default Extension="xml" ContentType="application/xml"/>' + "".join(overrides) + '</Types>')
        z.writestr("_rels/.rels",
                   '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
                   f'<Relationship Id="rId1" Type="{R}officeDocument" Target="word/document.xml"/></Relationships>')
        z.writestr("word/_rels/document.xml.rels",
                   '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
                   + "".join(links) + '</Relationships>')
        z.writestr("word/document.xml", f'<w:document {NS}><w:body>{body}</w:body></w:document>')

def pxml(text, style=None):
    """The XML of a paragraph with one run, in a paragraph style if one is given."""
    properties = f'<w:pPr><w:pStyle w:val="{style}"/></w:pPr>' if style else ""
    return f'<w:p>{properties}<w:r><w:t>{text}</w:t></w:r></w:p>'

def text_box(inside, twice=True):
    """The XML of a run that holds a text box with the paragraphs `inside`. Word writes a text box twice,
    as a drawing and as a fallback for the programs that do not know drawings, unless `twice` is false."""
    box = f'<w:txbxContent>{inside}</w:txbxContent>'
    drawing = ('<mc:Choice Requires="wps"><w:drawing><wp:anchor><a:graphic><a:graphicData><wps:wsp>'
               f'<wps:txbx>{box}</wps:txbx></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></mc:Choice>')
    fallback = f'<mc:Fallback><w:pict><v:shape><v:textbox>{box}</v:textbox></v:shape></w:pict></mc:Fallback>' if twice else ""
    return f'<w:r><mc:AlternateContent>{drawing}{fallback}</mc:AlternateContent></w:r>'

STYLES = "".join(f'<w:style w:type="paragraph" w:styleId="{i}"><w:name w:val="{n}"/></w:style>' for i, n in
                 [("Title", "Title"), ("Heading1", "heading 1"), ("Heading2", "heading 2"), ("ListParagraph", "List Paragraph")])
"#;

/// What `snippet` printed after `WORD_HELPERS`.
async fn word_python(ctx: &ToolContext, snippet: &str) -> String {
    python(ctx, &[WORD_HELPERS, snippet].concat()).await
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_paragraph_gives_its_pieces_of_text_each_with_the_element_that_holds_it() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // The tab in the paragraph's properties is a tab stop, not a character.
    let printed = word_python(
        &ctx,
        r#"
p = para('<w:pPr><w:tabs><w:tab w:val="left" w:pos="1245"/></w:tabs></w:pPr>'
         '<w:r><w:t>Hello</w:t><w:tab/><w:t xml:space="preserve"> big </w:t></w:r>'
         '<w:r><w:br/><w:t>world</w:t><w:noBreakHyphen/><w:t>wide</w:t></w:r>')
print([(name(el), s) for el, s in word.pieces(p)])
print(repr(word.text(p)))
"#,
    )
    .await;

    assert_eq!(
        printed,
        "[('t', 'Hello'), ('tab', '\\t'), ('t', ' big '), ('br', '\\n'), ('t', 'world'), \
         ('noBreakHyphen', '-'), ('t', 'wide')]\n'Hello\\t big \\nworld-wide'\n"
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_pending_insertion_is_part_of_the_text_and_a_pending_deletion_is_not() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // A move is a deletion where the text was and an insertion where it went. Real documents
    // write the text of a move with `w:t`, and may have a deletion inside a move.
    let printed = word_python(
        &ctx,
        r#"
p = para('<w:r><w:t xml:space="preserve">The term is </w:t></w:r>'
         '<w:del w:id="1" w:author="Alice"><w:r><w:delText>30</w:delText></w:r></w:del>'
         '<w:ins w:id="2" w:author="Bob"><w:r><w:t>60</w:t></w:r></w:ins>'
         '<w:r><w:t xml:space="preserve"> days</w:t></w:r>'
         '<w:moveFrom w:id="3" w:author="Bob"><w:r><w:t> gone</w:t></w:r></w:moveFrom>'
         '<w:moveTo w:id="4" w:author="Bob"><w:r><w:t> here</w:t></w:r>'
         '<w:del w:id="5" w:author="Bob"><w:r><w:delText> not here</w:delText></w:r></w:del></w:moveTo>')
print(repr(word.text(p)))
"#,
    )
    .await;

    assert_eq!(printed, "'The term is 60 days here'\n");
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn what_wraps_text_is_read_through_and_what_is_not_text_is_left_out() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // The instruction of a field is hidden and its result shown; a note call, a comment anchor and
    // a bookmark are marks, not text.
    let printed = word_python(
        &ctx,
        r#"
p = para('<w:r><w:t xml:space="preserve">See </w:t></w:r>'
         '<w:hyperlink r:id="rId5"><w:r><w:t>the link</w:t></w:r></w:hyperlink>'
         '<w:r><w:t xml:space="preserve"> on page </w:t></w:r>'
         '<w:r><w:fldChar w:fldCharType="begin"/></w:r>'
         '<w:r><w:instrText xml:space="preserve"> PAGE </w:instrText></w:r>'
         '<w:r><w:fldChar w:fldCharType="separate"/></w:r>'
         '<w:r><w:t>7</w:t></w:r>'
         '<w:r><w:fldChar w:fldCharType="end"/></w:r>'
         '<w:fldSimple w:instr=" DATE "><w:r><w:t xml:space="preserve"> today</w:t></w:r></w:fldSimple>'
         '<w:sdt><w:sdtPr><w:alias w:val="Client"/></w:sdtPr>'
         '<w:sdtContent><w:r><w:t xml:space="preserve"> Acme</w:t></w:r></w:sdtContent></w:sdt>'
         '<w:smartTag w:uri="x" w:element="place"><w:r><w:t>.</w:t></w:r></w:smartTag>'
         '<w:bookmarkStart w:id="0" w:name="b"/><w:proofErr w:type="spellStart"/>'
         '<w:commentRangeStart w:id="0"/><w:r><w:footnoteReference w:id="2"/></w:r>'
         '<w:commentRangeEnd w:id="0"/><w:r><w:commentReference w:id="0"/></w:r>')
print(repr(word.text(p)))
"#,
    )
    .await;

    assert_eq!(printed, "'See the link on page 7 today Acme.'\n");
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn the_paragraphs_of_a_part_come_once_and_in_reading_order_wherever_they_are() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // Word writes a text box twice, as a drawing and as a fallback for old readers: the box is read
    // once. Its paragraphs follow the paragraph that holds it, and are not part of that one's text.
    let printed = word_python(
        &ctx,
        r#"
root = part("body",
    '<w:p><w:r><w:t>one</w:t></w:r></w:p>'
    '<w:p><w:r><w:t>host</w:t></w:r>' + text_box('<w:p><w:r><w:t>in the box</w:t></w:r></w:p>') + '<w:r><w:t> after</w:t></w:r></w:p>'
    '<w:tbl><w:tr><w:tc><w:p><w:r><w:t>cell A</w:t></w:r></w:p></w:tc>'
    '<w:tc><w:tbl><w:tr><w:tc><w:p><w:r><w:t>nested</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p/></w:tc></w:tr></w:tbl>'
    '<w:sdt><w:sdtPr/><w:sdtContent><w:p><w:r><w:t>in the control</w:t></w:r></w:p></w:sdtContent></w:sdt>'
    '<w:p><w:sdt><w:sdtContent><w:r><w:t>inline</w:t></w:r></w:sdtContent></w:sdt></w:p>')
print([word.text(p) for p in word.paragraphs(root)])
"#,
    )
    .await;

    assert_eq!(
        printed,
        "['one', 'host after', 'in the box', 'cell A', 'nested', '', 'in the control', 'inline']\n"
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn the_parts_that_hold_text_are_the_body_then_headers_footers_and_notes() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // Targets are relative to the part that declares them, or absolute. The styles and the
    // comments are parts of the document, and not text of it.
    let printed = word_python(
        &ctx,
        r#"
import zipfile
from cedar_office import Archive

R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/"
def rels(*items):
    return ('<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
            + "".join(f'<Relationship Id="{i}" Type="{R}{kind}" Target="{target}"/>' for i, kind, target in items)
            + '</Relationships>')
def xml(tag, text):
    return f'<w:{tag} {NS}><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:{tag}>'

with zipfile.ZipFile("parts.docx", "w") as z:
    z.writestr("word/document.xml", xml("document", "body"))
    z.writestr("word/_rels/document.xml.rels", rels(
        ("rId1", "styles", "styles.xml"), ("rId2", "endnotes", "/word/endnotes.xml"),
        ("rId3", "footer", "footer1.xml"), ("rId4", "header", "header1.xml"),
        ("rId5", "footnotes", "footnotes.xml"), ("rId6", "comments", "comments.xml"),
        ("rId7", "header", "header2.xml"), ("rId8", "hyperlink", "https://example.com/")))
    for part_name, tag in (("styles", "styles"), ("endnotes", "endnotes"), ("footer1", "ftr"), ("header1", "hdr"),
                           ("footnotes", "footnotes"), ("comments", "comments"), ("header2", "hdr")):
        z.writestr(f"word/{part_name}.xml", xml(tag, part_name))

with Archive("parts.docx") as doc:
    for name, root in word.parts(doc):
        print(name, [word.text(p) for p in word.paragraphs(root)])
"#,
    )
    .await;

    assert_eq!(
        printed,
        "word/document.xml ['body']\n\
         word/header1.xml ['header1']\n\
         word/header2.xml ['header2']\n\
         word/footer1.xml ['footer1']\n\
         word/footnotes.xml ['footnotes']\n\
         word/endnotes.xml ['endnotes']\n"
    );
}

// -- what `read_document` shows of a Word document ----------------------------------------------

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_word_document_whose_main_part_has_another_name_is_read_in_full() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // Word on the web writes word/document2.xml, and its relationships in a file named after it.
    python(
        &ctx,
        &[
            ZIP_HELPERS,
            WORD_HELPERS,
            r#"
make_docx("usual.docx", pxml("Body text") + pxml("Terms", "Heading1"), {"styles": STYLES, "header1": pxml("Page header")})
rename_main("usual.docx", "renamed.docx", "word/document.xml", "word/document2.xml")
"#,
        ]
        .concat(),
    )
    .await;

    assert_eq!(
        read(&ctx, "renamed.docx").await.unwrap(),
        "renamed.docx: Word document, 0 tables\n\n\
         Body text\n\n\
         ## Terms\n\n\
         --- header ---\n\
         Page header\n\n"
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_word_document_is_read_in_full_and_each_thing_once() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // Headings, a list, a text box (written twice, as Word does), a table whose first cell spans two
    // columns and whose second holds another table, a content control around a paragraph, a header,
    // a footer, and the notes (each note part starts with the separator Word puts there).
    python(
        &ctx,
        &[
            WORD_HELPERS,
            r#"
host = '<w:p><w:r><w:t>Host</w:t></w:r>' + text_box(pxml("In the box")) + '</w:p>'
table = ('<w:tbl><w:tr><w:tc><w:tcPr><w:gridSpan w:val="2"/></w:tcPr>' + pxml("Header") + '</w:tc></w:tr>'
         '<w:tr><w:tc>' + pxml("a") + '</w:tc><w:tc>' + pxml("b")
         + '<w:tbl><w:tr><w:tc>' + pxml("x") + '</w:tc><w:tc>' + pxml("y") + '</w:tc></w:tr></w:tbl><w:p/></w:tc></w:tr></w:tbl>')
body = (pxml("Contract", "Title") + pxml("Terms", "Heading1") + pxml("Scope", "Heading2") + pxml("Plain.")
        + pxml("First item", "ListParagraph") + '<w:p/>' + host + table
        + '<w:sdt><w:sdtPr/><w:sdtContent>' + pxml("In a control") + '</w:sdtContent></w:sdt>')
separator = '<w:p><w:r><w:separator/></w:r></w:p>'
make_docx("contract.docx", body, {
    "styles": STYLES, "header1": pxml("Page header"), "footer1": pxml("Page footer"),
    "footnotes": f'<w:footnote w:type="separator" w:id="-1">{separator}</w:footnote><w:footnote w:id="1">' + pxml("Note one") + '</w:footnote>',
    "endnotes": f'<w:endnote w:type="separator" w:id="-1">{separator}</w:endnote><w:endnote w:id="1">' + pxml("End one") + '</w:endnote>'})
"#,
        ]
        .concat(),
    )
    .await;

    assert_eq!(
        read(&ctx, "contract.docx").await.unwrap(),
        "contract.docx: Word document, 1 table\n\n\
         # Contract\n\n\
         ## Terms\n\n\
         ### Scope\n\n\
         Plain.\n\n\
         - First item\n\n\
         Host\n\n\
         [text box] In the box\n\n\n\
         | Header |  |\n\
         |---|---|\n\
         | a | b<br>[nested table: x / y] |\n\n\
         In a control\n\n\
         --- header ---\n\
         Page header\n\n\
         --- footer ---\n\
         Page footer\n\n\
         --- footnotes ---\n\
         [^1]: Note one\n\n\
         --- endnotes ---\n\
         [^e1]: End one\n\n"
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn tracked_changes_are_marked_in_place_with_their_author_and_counted() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // A replacement is a deletion and an insertion; a move is a deletion where the text was and an
    // insertion where it went. A change of formatting is counted, and not shown.
    python(
        &ctx,
        &[
            WORD_HELPERS,
            r#"
def run(text):
    return f'<w:r><w:t xml:space="preserve">{text}</w:t></w:r>'

body = ('<w:p>' + run("The term is ")
        + '<w:del w:id="1" w:author="Alice" w:date="2026-12-01T10:00:00Z"><w:r><w:delText>30</w:delText></w:r></w:del>'
        + '<w:ins w:id="2" w:author="Bob" w:date="2026-12-01T11:00:00Z">' + run("60") + '</w:ins>' + run(" days.") + '</w:p>'
        '<w:p>' + run("Keep ") + '<w:moveFrom w:id="3" w:author="Bob">' + run("this") + '</w:moveFrom>' + run("and ")
        + '<w:moveTo w:id="4" w:author="Bob">' + run("this") + '</w:moveTo>' + run(".") + '</w:p>'
        '<w:p><w:r><w:rPr><w:b/><w:rPrChange w:id="5" w:author="Carol"><w:rPr/></w:rPrChange></w:rPr><w:t>Bold now.</w:t></w:r></w:p>')
make_docx("terms.docx", body)
"#,
        ]
        .concat(),
    )
    .await;

    assert_eq!(
        read(&ctx, "terms.docx").await.unwrap(),
        "terms.docx: Word document, 0 tables, 4 tracked changes (by Alice, Bob), \
         1 formatting change (by Carol) not shown\n\n\
         The term is [deleted by Alice: 30][inserted by Bob: 60] days.\n\n\
         Keep [moved away by Bob: this]and [moved here by Bob: this].\n\n\
         Bold now.\n\n"
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_comment_is_marked_where_its_passage_ends_with_the_passage_and_its_author() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    python(
        &ctx,
        &[
            WORD_HELPERS,
            r#"
body = ('<w:p><w:r><w:t xml:space="preserve">The </w:t></w:r><w:commentRangeStart w:id="0"/>'
        '<w:r><w:t>liability cap</w:t></w:r><w:commentRangeEnd w:id="0"/>'
        '<w:r><w:commentReference w:id="0"/></w:r><w:r><w:t xml:space="preserve"> applies.</w:t></w:r></w:p>')
comment = ('<w:comment w:id="0" w:author="Alice" w:date="2026-12-01T10:00:00Z" w:initials="A">'
           + pxml("To confirm with legal.") + '</w:comment>')
make_docx("review.docx", body, {"comments": comment})
"#,
        ]
        .concat(),
    )
    .await;

    assert_eq!(
        read(&ctx, "review.docx").await.unwrap(),
        "review.docx: Word document, 0 tables, 1 comment (by Alice)\n\n\
         The liability cap[comment by Alice on \"liability cap\": To confirm with legal.] applies.\n\n"
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_comment_or_a_note_called_inside_a_tracked_deletion_is_shown_and_counted() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // Text that is commented and then deleted with tracking on: Word keeps the call of the comment
    // in a deletion of its own, which holds nothing to show but the call. So does a note that is
    // called from deleted text.
    python(
        &ctx,
        &[
            WORD_HELPERS,
            r#"
def deleted(id, inside):
    return f'<w:del w:id="{id}" w:author="Alice" w:date="2026-12-01T10:00:00Z">{inside}</w:del>'

body = ('<w:p><w:r><w:t xml:space="preserve">Keep. </w:t></w:r><w:commentRangeStart w:id="0"/>'
        + deleted(1, '<w:r><w:delText>liability cap</w:delText></w:r>') + '<w:commentRangeEnd w:id="0"/>'
        + deleted(2, '<w:r><w:commentReference w:id="0"/></w:r>') + '</w:p>')
comment = ('<w:comment w:id="0" w:author="Carol" w:date="2026-12-01T10:00:00Z" w:initials="C">'
           + pxml("Why drop this?") + '</w:comment>')
make_docx("comment.docx", body, {"comments": comment})

body = '<w:p><w:r><w:t>Claim</w:t></w:r>' + deleted(3, '<w:r><w:footnoteReference w:id="1"/></w:r>') + '<w:r><w:t>.</w:t></w:r></w:p>'
note = ('<w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>'
        '<w:footnote w:id="1">' + pxml("The note text.") + '</w:footnote>')
make_docx("note.docx", body, {"footnotes": note})
"#,
        ]
        .concat(),
    )
    .await;

    // The deletion of the call is not a change to count or to show: the comment is, as anywhere else.
    assert_eq!(
        read(&ctx, "comment.docx").await.unwrap(),
        "comment.docx: Word document, 0 tables, 1 tracked change (by Alice), 1 comment (by Carol)\n\n\
         Keep. [deleted by Alice: liability cap]\
         [comment by Carol on \"liability cap\": Why drop this?]\n\n"
    );
    assert_eq!(
        read(&ctx, "note.docx").await.unwrap(),
        "note.docx: Word document, 0 tables\n\n\
         Claim[^1].\n\n\
         --- footnotes ---\n\
         [^1]: The note text.\n\n"
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_paragraph_mark_that_is_a_tracked_change_is_shown_and_a_whole_paragraph_counts_once() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // Two paragraphs joined by deleting the mark of the first, an empty paragraph made by inserting a
    // mark, then a whole paragraph inserted and a whole one deleted, each with its mark.
    python(
        &ctx,
        &[
            WORD_HELPERS,
            r#"
def mark(kind, id, author):
    return f'<w:pPr><w:rPr><w:{kind} w:id="{id}" w:author="{author}" w:date="2026-12-01T10:00:00Z"/></w:rPr></w:pPr>'

def change(kind, id, author, run):
    return f'<w:{kind} w:id="{id}" w:author="{author}" w:date="2026-12-01T10:00:00Z">{run}</w:{kind}>'

body = ('<w:p>' + mark("del", 1, "Alice") + '<w:r><w:t xml:space="preserve">First half </w:t></w:r></w:p>'
        '<w:p><w:r><w:t>second half.</w:t></w:r></w:p>'
        '<w:p>' + mark("ins", 2, "Bob") + '</w:p>'
        '<w:p>' + mark("ins", 3, "Bob") + change("ins", 4, "Bob", '<w:r><w:t>Brand new.</w:t></w:r>') + '</w:p>'
        '<w:p>' + mark("del", 5, "Alice") + change("del", 6, "Alice", '<w:r><w:delText>Gone.</w:delText></w:r>') + '</w:p>')
make_docx("marks.docx", body)
"#,
        ]
        .concat(),
    )
    .await;

    assert_eq!(
        read(&ctx, "marks.docx").await.unwrap(),
        "marks.docx: Word document, 0 tables, 4 tracked changes (by Alice, Bob)\n\n\
         First half [deleted by Alice: ¶]\n\n\
         second half.\n\n\
         [inserted by Bob: ¶]\n\n\
         [inserted by Bob: Brand new.]\n\n\
         [deleted by Alice: Gone.]\n\n"
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn the_tracked_changes_of_formatting_are_counted_with_their_authors() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    python(
        &ctx,
        &[
            WORD_HELPERS,
            r#"
body = ('<w:p><w:pPr><w:jc w:val="center"/><w:pPrChange w:id="1" w:author="Eve" w:date="2026-12-01T10:00:00Z"><w:pPr/></w:pPrChange></w:pPr>'
        '<w:r><w:rPr><w:b/><w:rPrChange w:id="2" w:author="Dana" w:date="2026-12-01T10:00:00Z"><w:rPr/></w:rPrChange></w:rPr><w:t>Bold now.</w:t></w:r></w:p>'
        '<w:p><w:r><w:rPr><w:i/><w:rPrChange w:id="3" w:author="Dana" w:date="2026-12-01T10:00:00Z"><w:rPr/></w:rPrChange></w:rPr><w:t>Italic now.</w:t></w:r></w:p>')
make_docx("format.docx", body)
"#,
        ]
        .concat(),
    )
    .await;

    assert_eq!(
        read(&ctx, "format.docx").await.unwrap(),
        "format.docx: Word document, 0 tables, 3 formatting changes (by Eve, Dana) not shown\n\n\
         Bold now.\n\n\
         Italic now.\n\n"
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_comment_on_two_ranges_is_shown_and_counted_once() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // One comment, two ranges, and either one call after both ranges or one after each.
    python(
        &ctx,
        &[
            WORD_HELPERS,
            r#"
comment = ('<w:comment w:id="0" w:author="Carol" w:date="2026-12-01T10:00:00Z" w:initials="C">'
           + pxml("One comment, two ranges.") + '</w:comment>')
def run(text):
    return f'<w:r><w:t xml:space="preserve">{text}</w:t></w:r>'
start, end, call = '<w:commentRangeStart w:id="0"/>', '<w:commentRangeEnd w:id="0"/>', '<w:r><w:commentReference w:id="0"/></w:r>'

make_docx("once.docx", '<w:p>' + start + run("first range") + end + run(" between ") + start + run("second range") + end + call + '</w:p>',
          {"comments": comment})
make_docx("twice.docx", '<w:p>' + start + run("first range") + end + call + run(" between ") + start + run("second range") + end + call + '</w:p>',
          {"comments": comment})
"#,
        ]
        .concat(),
    )
    .await;

    assert_eq!(
        read(&ctx, "once.docx").await.unwrap(),
        "once.docx: Word document, 0 tables, 1 comment (by Carol)\n\n\
         first range between second range\
         [comment by Carol on \"first range … second range\": One comment, two ranges.]\n\n"
    );
    assert_eq!(
        read(&ctx, "twice.docx").await.unwrap(),
        "twice.docx: Word document, 0 tables, 1 comment (by Carol)\n\n\
         first range[comment by Carol on \"first range\": One comment, two ranges.] between second range\n\n"
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_table_cell_spans_at_most_the_columns_that_word_has() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // A table in Word has at most 63 columns. A file can say that a cell spans twenty million, which
    // would make a row of that many cells.
    python(
        &ctx,
        &[
            WORD_HELPERS,
            r#"
for name, span in (("wide.docx", 20_000_000), ("full.docx", 63)):
    make_docx(name, f'<w:tbl><w:tr><w:tc><w:tcPr><w:gridSpan w:val="{span}"/></w:tcPr>{pxml("x")}</w:tc></w:tr></w:tbl>')
"#,
        ]
        .concat(),
    )
    .await;

    let full = read(&ctx, "full.docx").await.unwrap();
    assert!(
        full.contains(&format!("\n| x{} |\n", " | ".repeat(62))),
        "{full}"
    );
    assert_eq!(
        read(&ctx, "wide.docx").await.unwrap(),
        full.replace("full.docx", "wide.docx")
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_part_is_found_whatever_the_case_or_the_percent_encoding_of_the_name_that_links_to_it() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // Part names are not case sensitive, and a character of one can be written as % and two digits.
    python(
        &ctx,
        &[
            WORD_HELPERS,
            r#"
make_docx("plain.docx", pxml("Body"), {"header1": pxml("Page header")})
for name, target in (("upper.docx", "Header1.xml"), ("encoded.docx", "header%31.xml"), ("absolute.docx", "/WORD/HEADER1.XML")):
    with zipfile.ZipFile("plain.docx") as source, zipfile.ZipFile(name, "w") as out:
        for item in source.infolist():
            data = source.read(item)
            if item.filename == "word/_rels/document.xml.rels":
                data = data.replace(b'Target="header1.xml"', f'Target="{target}"'.encode())
            out.writestr(item, data)
"#,
        ]
        .concat(),
    )
    .await;

    for name in ["upper.docx", "encoded.docx", "absolute.docx"] {
        assert_eq!(
            read(&ctx, name).await.unwrap(),
            format!("{name}: Word document, 0 tables\n\nBody\n\n--- header ---\nPage header\n\n"),
            "{name}"
        );
    }
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn an_equation_and_a_symbol_are_shown_where_they_are_and_are_not_part_of_the_text() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // An equation is the `m:t` of its runs end to end, whatever it is made of (a power here), and a
    // paragraph that is only an equation is not empty. A symbol is a character of a font that has
    // a code and no text: Wingdings F0FE is a checked box. Neither is part of the text of the
    // paragraph, which is what `word.text` gives.
    let printed = word_python(
        &ctx,
        r#"
inline = ('<m:oMath><m:r><m:t>A=π</m:t></m:r>'
          '<m:sSup><m:e><m:r><m:t>r</m:t></m:r></m:e><m:sup><m:r><m:t>2</m:t></m:r></m:sup></m:sSup></m:oMath>')
display = '<m:oMathPara><m:oMath><m:r><m:t>x=1</m:t></m:r></m:oMath></m:oMathPara>'
body = ('<w:p><w:r><w:t xml:space="preserve">The area is </w:t></w:r>' + inline + '<w:r><w:t>.</w:t></w:r></w:p>'
        '<w:p>' + display + '</w:p>'
        '<w:p><w:r><w:t xml:space="preserve">Accepted: </w:t></w:r><w:r><w:sym w:font="Wingdings" w:char="F0FE"/></w:r></w:p>')
make_docx("math.docx", body)
from cedar_office import Archive
with Archive("math.docx") as doc:
    print([word.text(p) for p in word.paragraphs(doc.xml("word/document.xml"))])
"#,
    )
    .await;
    assert_eq!(printed, "['The area is .', '', 'Accepted: ']\n");

    assert_eq!(
        read(&ctx, "math.docx").await.unwrap(),
        "math.docx: Word document, 0 tables\n\n\
         The area is [equation: A=πr2].\n\n\
         [equation: x=1]\n\n\
         Accepted: [symbol: Wingdings F0FE]\n\n"
    );
}

/// What the snippets about charts in a Word document start with, after `WORD_HELPERS`:
/// `chart_xml(title, change)` is the XML of a chart that python-pptx writes (the part is the same in
/// Word), `chart_paragraph(rid)` a paragraph that holds a chart, and `add_charts(path, parts)`
/// puts chart parts, by relationship id, in a file made by `make_docx`.
const CHART_HELPERS: &str = r#"
from lxml import etree
from pptx import Presentation
from pptx.chart.data import CategoryChartData
from pptx.enum.chart import XL_CHART_TYPE
from pptx.util import Inches

C = "http://schemas.openxmlformats.org/drawingml/2006/chart"

def chart_xml(title, change=None):
    deck = Presentation()
    slide = deck.slides.add_slide(deck.slide_layouts[5])
    data = CategoryChartData()
    data.categories = ["North", "South"]
    data.add_series("2025", (12, 34))
    frame = slide.shapes.add_chart(XL_CHART_TYPE.COLUMN_CLUSTERED, 0, 0, Inches(3), Inches(3), data)
    frame.chart.has_title = True
    frame.chart.chart_title.text_frame.text = title
    root = frame.chart_part._element
    for link in root.findall(f"{{{C}}}externalData"):
        root.remove(link)
    if change:
        change(root)
    return etree.tostring(root, xml_declaration=True, encoding="UTF-8", standalone=True)

def chart_paragraph(rid):
    return ('<w:p><w:r><w:drawing><wp:inline><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart">'
            f'<c:chart xmlns:c="{C}" r:id="{rid}"/></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>')

def add_charts(path, parts, owners=("document",), content_type="application/vnd.openxmlformats-officedocument.drawingml.chart+xml"):
    # The parts that refer to a chart (the document, a header, the footnotes) each have their own
    # relationships, so each gets the link to the chart parts.
    R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart"
    links = "".join(f'<Relationship Id="{rid}" Type="{R}" Target="charts/{rid}.xml"/>' for rid in parts)
    overrides = "".join(f'<Override PartName="/word/charts/{rid}.xml" ContentType="{content_type}"/>' for rid in parts)
    own = {f"word/_rels/{owner}.xml.rels" for owner in owners}
    with zipfile.ZipFile(path) as source, zipfile.ZipFile("with-" + path, "w") as out:
        for item in source.infolist():
            data = source.read(item)
            if item.filename in own:
                own.discard(item.filename)
                data = data.replace(b"</Relationships>", links.encode() + b"</Relationships>")
            if item.filename == "[Content_Types].xml":
                data = data.replace(b"</Types>", overrides.encode() + b"</Types>")
            out.writestr(item, data)
        for name in own:
            out.writestr(name, '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">' + links + '</Relationships>')
        for rid, xml in parts.items():
            out.writestr(f"word/charts/{rid}.xml", xml)
"#;

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_chart_of_a_word_document_is_read_where_it_is_as_in_a_presentation() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // The chart is the paragraph that holds it: its kind and title, then its numbers as a table, as
    // for a slide. It is not text of the paragraph.
    let printed = word_python(
        &ctx,
        &[
            CHART_HELPERS,
            r#"
body = pxml("Sales") + chart_paragraph("chart1") + pxml("After the chart.")
make_docx("plain.docx", body)
add_charts("plain.docx", {"chart1": chart_xml("Sales by region")})
from cedar_office import Archive
with Archive("with-plain.docx") as doc:
    print([word.text(p) for p in word.paragraphs(doc.xml(doc.main))])
"#,
        ]
        .concat(),
    )
    .await;
    assert_eq!(printed, "['Sales', '', 'After the chart.']\n");

    assert_eq!(
        read(&ctx, "with-plain.docx").await.unwrap(),
        "with-plain.docx: Word document, 0 tables\n\n\
         Sales\n\n\
         [chart: column clustered, \"Sales by region\"]\n\
         |  | 2025 |\n\
         |---|---|\n\
         | North | 12 |\n\
         | South | 34 |\n\n\
         After the chart.\n\n"
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_chart_of_a_word_document_with_numbers_out_of_bounds_says_so_and_the_reading_goes_on() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    python(
        &ctx,
        &[
            WORD_HELPERS,
            CHART_HELPERS,
            r#"
def too_many(root):
    next(root.iter(f"{{{C}}}val")).find(f".//{{{C}}}ptCount").set("val", "2000000000")

make_docx("many.docx", chart_paragraph("chart1") + pxml("After the chart."))
add_charts("many.docx", {"chart1": chart_xml("Sales by region", too_many)})
"#,
        ]
        .concat(),
    )
    .await;

    assert_eq!(
        read(&ctx, "with-many.docx").await.unwrap(),
        "with-many.docx: Word document, 0 tables\n\n\
         [chart: column clustered, \"Sales by region\", its numbers could not be read]\n\n\
         After the chart.\n\n\n\
         [warnings]\n\
         a chart's numbers could not be read (a chart has '2000000000' points, which is not between 0 and 1048576)"
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn an_extended_chart_is_named_and_its_numbers_are_said_to_be_unreadable() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // Word 2016 writes a waterfall, a treemap and the like as an extended chart, in a part of its
    // own, with a picture for programs that don't know it that is not read as well.
    python(
        &ctx,
        &[
            WORD_HELPERS,
            CHART_HELPERS,
            r#"
CX = "http://schemas.microsoft.com/office/drawing/2014/chartex"
extended = (f'<cx:chartSpace xmlns:cx="{CX}" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><cx:chart>'
            '<cx:title pos="t" align="ctr" overlay="0"><cx:tx><cx:rich><a:bodyPr/><a:p><a:r><a:t>Bridge</a:t></a:r></a:p></cx:rich></cx:tx></cx:title>'
            '<cx:plotArea><cx:plotAreaRegion><cx:series layoutId="boxWhisker"><cx:dataId val="0"/></cx:series></cx:plotAreaRegion></cx:plotArea>'
            '</cx:chart></cx:chartSpace>').encode()
paragraph = ('<w:p><w:r><mc:AlternateContent><mc:Choice Requires="cx1"><w:drawing><wp:inline><a:graphic>'
             f'<a:graphicData uri="{CX}"><cx:chart xmlns:cx="{CX}" r:id="chart1"/></a:graphicData></a:graphic></wp:inline></w:drawing></mc:Choice>'
             '<mc:Fallback><w:t>a picture, not read</w:t></mc:Fallback></mc:AlternateContent></w:r></w:p>')
make_docx("extended.docx", paragraph + pxml("After the chart."))
add_charts("extended.docx", {"chart1": extended}, content_type="application/vnd.ms-office.chartex+xml")
"#,
        ]
        .concat(),
    )
    .await;

    assert_eq!(
        read(&ctx, "with-extended.docx").await.unwrap(),
        "with-extended.docx: Word document, 0 tables\n\n\
         [chart: box whisker, \"Bridge\", its numbers could not be read]\n\n\
         After the chart.\n\n\n\
         [warnings]\n\
         a chart's numbers could not be read (it is an extended chart, which is not read)"
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_chart_in_a_text_box_is_shown_once_in_the_text_box() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // The drawing of the text box is in the paragraph that holds it, and so is the chart inside the
    // text box: it must not be read for that paragraph as well as for the paragraph of the box.
    python(
        &ctx,
        &[
            WORD_HELPERS,
            CHART_HELPERS,
            r#"
host = '<w:p><w:r><w:t>Host</w:t></w:r>' + text_box(chart_paragraph("chart1"), twice=False) + '</w:p>'
make_docx("box.docx", host + pxml("After."))
add_charts("box.docx", {"chart1": chart_xml("Sales by region")})
"#,
        ]
        .concat(),
    )
    .await;

    assert_eq!(
        read(&ctx, "with-box.docx").await.unwrap(),
        "with-box.docx: Word document, 0 tables\n\n\
         Host\n\n\
         [text box] [chart: column clustered, \"Sales by region\"]\n\
         |  | 2025 |\n\
         |---|---|\n\
         | North | 12 |\n\
         | South | 34 |\n\n\
         After.\n\n"
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn the_numbers_of_a_chart_are_written_wherever_the_chart_is() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // A chart in a table cell has its mark in the cell, and its numbers after the table, under the
    // same mark; one in a footnote has them after the note; one in a header, as in the body, after
    // its paragraph. None has its mark without its numbers.
    python(
        &ctx,
        &[
            WORD_HELPERS,
            CHART_HELPERS,
            r#"
table = '<w:tbl><w:tr><w:tc>' + chart_paragraph("chart1") + '</w:tc></w:tr></w:tbl>'
note = '<w:footnote w:id="1">' + chart_paragraph("chart1") + '</w:footnote>'
make_docx("places.docx", pxml("Before.") + table + pxml("After."),
          {"header1": chart_paragraph("chart1"), "footnotes": note})
add_charts("places.docx", {"chart1": chart_xml("Sales by region")}, owners=("document", "header1", "footnotes"))
"#,
        ]
        .concat(),
    )
    .await;

    let chart = "[chart: column clustered, \"Sales by region\"]\n\
                 |  | 2025 |\n\
                 |---|---|\n\
                 | North | 12 |\n\
                 | South | 34 |\n";
    assert_eq!(
        read(&ctx, "with-places.docx").await.unwrap(),
        format!(
            "with-places.docx: Word document, 1 table\n\n\
             Before.\n\n\n\
             | [chart: column clustered, \"Sales by region\"] |\n\
             |---|\n\n\
             {chart}\n\
             After.\n\n\
             --- header ---\n\
             {chart}\n\
             --- footnotes ---\n\
             [^1]: [chart: column clustered, \"Sales by region\"]\n\
             {chart}\n"
        )
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_checkbox_shows_its_state_and_a_form_field_shows_its_value() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // A form field is a complex field whose first `fldChar` carries its data. A checkbox has no
    // result to show, so its state is read: `w:checked` when the box was clicked, otherwise the
    // default. Written as Word does, a text field and a drop-down have their value as the result.
    python(
        &ctx,
        &[
            WORD_HELPERS,
            r#"
def field(instruction, data, result=""):
    return ('<w:r><w:fldChar w:fldCharType="begin"><w:ffData>' + data + '</w:ffData></w:fldChar></w:r>'
            f'<w:r><w:instrText xml:space="preserve"> {instruction} </w:instrText></w:r>'
            '<w:r><w:fldChar w:fldCharType="separate"/></w:r>'
            + (f'<w:r><w:t>{result}</w:t></w:r>' if result else '')
            + '<w:r><w:fldChar w:fldCharType="end"/></w:r>')

def label(text):
    return f'<w:r><w:t xml:space="preserve">{text}</w:t></w:r>'

def box(*state):
    return field("FORMCHECKBOX", "<w:name w:val='C'/><w:checkBox><w:sizeAuto/>" + "".join(state) + "</w:checkBox>")

drop_down = "<w:name w:val='D'/><w:ddList><w:result w:val='1'/><w:listEntry w:val='Spain'/><w:listEntry w:val='France'/></w:ddList>"
body = ('<w:p>' + label("Name: ") + field("FORMTEXT", "<w:name w:val='N'/><w:textInput/>", "John") + '</w:p>'
        '<w:p>' + label("Country: ") + field("FORMDROPDOWN", drop_down, "France") + '</w:p>'
        '<w:p>' + label("Ticked: ") + box("<w:default w:val='0'/>", "<w:checked/>") + '</w:p>'
        '<w:p>' + label("Not ticked: ") + box("<w:default w:val='1'/>", "<w:checked w:val='0'/>") + '</w:p>'
        '<w:p>' + label("Ticked by default: ") + box("<w:default w:val='1'/>") + '</w:p>'
        '<w:p>' + label("Not ticked by default: ") + box("<w:default w:val='0'/>") + '</w:p>')
make_docx("form.docx", body)
"#,
        ]
        .concat(),
    )
    .await;

    assert_eq!(
        read(&ctx, "form.docx").await.unwrap(),
        "form.docx: Word document, 0 tables\n\n\
         Name: John\n\n\
         Country: France\n\n\
         Ticked: [checkbox: checked]\n\n\
         Not ticked: [checkbox: unchecked]\n\n\
         Ticked by default: [checkbox: checked]\n\n\
         Not ticked by default: [checkbox: unchecked]\n\n"
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_drop_down_without_text_shows_the_entry_it_has_chosen_and_one_with_text_shows_it_once() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // The choice is an index from zero into the list: `w:result`, else `w:default`, else the first
    // entry; an index outside the list does not count. A field that has its own text keeps it.
    python(
        &ctx,
        &[
            WORD_HELPERS,
            r#"
def drop_down(result=None, default=None, text=""):
    state = ((f"<w:default w:val='{default}'/>" if default is not None else "")
             + (f"<w:result w:val='{result}'/>" if result is not None else ""))
    data = f"<w:name w:val='D'/><w:ddList>{state}" + "".join(f"<w:listEntry w:val='{e}'/>" for e in ("One", "Two", "Three")) + "</w:ddList>"
    return ('<w:r><w:fldChar w:fldCharType="begin"><w:ffData>' + data + '</w:ffData></w:fldChar></w:r>'
            '<w:r><w:instrText xml:space="preserve"> FORMDROPDOWN </w:instrText></w:r>'
            '<w:r><w:fldChar w:fldCharType="separate"/></w:r>'
            + (f'<w:r><w:t>{text}</w:t></w:r>' if text else '')
            + '<w:r><w:fldChar w:fldCharType="end"/></w:r>')

def line(label, field):
    return f'<w:p><w:r><w:t xml:space="preserve">{label}: </w:t></w:r>{field}</w:p>'

body = (line("By result", drop_down(result=2, default=0)) + line("By default", drop_down(default=1))
        + line("First", drop_down()) + line("Outside the list", drop_down(result=9, default=1))
        + line("Outside, no default", drop_down(result=9)) + line("With text", drop_down(result=1, text="Two")))
make_docx("choices.docx", body)
"#,
        ]
        .concat(),
    )
    .await;

    assert_eq!(
        read(&ctx, "choices.docx").await.unwrap(),
        "choices.docx: Word document, 0 tables\n\n\
         By result: [dropdown: Three]\n\n\
         By default: [dropdown: Two]\n\n\
         First: [dropdown: One]\n\n\
         Outside the list: [dropdown: Two]\n\n\
         Outside, no default: [dropdown: One]\n\n\
         With text: Two\n\n"
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_note_is_called_where_it_is_cited_and_footnotes_and_endnotes_do_not_share_numbers() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    python(
        &ctx,
        &[
            WORD_HELPERS,
            r#"
body = ('<w:p><w:r><w:t>Text</w:t></w:r><w:r><w:footnoteReference w:id="1"/></w:r>'
        '<w:r><w:t xml:space="preserve"> more</w:t></w:r><w:r><w:endnoteReference w:id="1"/></w:r></w:p>')
separator = '<w:p><w:r><w:separator/></w:r></w:p>'
make_docx("notes.docx", body, {
    "footnotes": f'<w:footnote w:type="separator" w:id="-1">{separator}</w:footnote><w:footnote w:id="1">' + pxml("Note one") + '</w:footnote>',
    "endnotes": f'<w:endnote w:type="separator" w:id="-1">{separator}</w:endnote><w:endnote w:id="1">' + pxml("End one") + '</w:endnote>'})
"#,
        ]
        .concat(),
    )
    .await;

    assert_eq!(
        read(&ctx, "notes.docx").await.unwrap(),
        "notes.docx: Word document, 0 tables\n\n\
         Text[^1] more[^e1]\n\n\
         --- footnotes ---\n\
         [^1]: Note one\n\n\
         --- endnotes ---\n\
         [^e1]: End one\n\n"
    );
}

// -- what `read_document` shows of an Excel workbook --------------------------------------------

/// What the workbook snippets start with: `make_xlsx(path, rows)` writes a workbook of one sheet,
/// `Data`, from the XML of its rows (and of one more sheet for each name in `more`; `head` is what
/// goes before the rows in each, such as the dimension), and `text(ref, value)` is a cell that
/// holds a string.
const XLSX_HELPERS: &str = r#"
import zipfile

def make_xlsx(path, rows, sheet="Data", more=None, head=""):
    main = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
    R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
    CT = "application/vnd.openxmlformats-officedocument.spreadsheetml."
    relationships = "http://schemas.openxmlformats.org/package/2006/relationships"
    sheets = {sheet: rows, **(more or {})}
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml",
                   '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
                   '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
                   '<Default Extension="xml" ContentType="application/xml"/>'
                   f'<Override PartName="/xl/workbook.xml" ContentType="{CT}sheet.main+xml"/>'
                   + "".join(f'<Override PartName="/xl/worksheets/sheet{i}.xml" ContentType="{CT}worksheet+xml"/>'
                             for i in range(1, len(sheets) + 1)) + '</Types>')
        z.writestr("_rels/.rels", f'<Relationships xmlns="{relationships}">'
                   f'<Relationship Id="rId1" Type="{R}/officeDocument" Target="xl/workbook.xml"/></Relationships>')
        z.writestr("xl/workbook.xml", f'<workbook xmlns="{main}" xmlns:r="{R}"><sheets>'
                   + "".join(f'<sheet name="{name}" sheetId="{i}" r:id="rId{i}"/>' for i, name in enumerate(sheets, 1))
                   + '</sheets></workbook>')
        z.writestr("xl/_rels/workbook.xml.rels", f'<Relationships xmlns="{relationships}">'
                   + "".join(f'<Relationship Id="rId{i}" Type="{R}/worksheet" Target="worksheets/sheet{i}.xml"/>'
                             for i in range(1, len(sheets) + 1)) + '</Relationships>')
        for i, body in enumerate(sheets.values(), 1):
            z.writestr(f"xl/worksheets/sheet{i}.xml", f'<worksheet xmlns="{main}">{head}<sheetData>{body}</sheetData></worksheet>')

def text(ref, value):
    return f'<c r="{ref}" t="inlineStr"><is><t>{value}</t></is></c>'
"#;

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn formulas_are_counted_and_one_without_a_value_does_not_look_like_an_empty_cell() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // As a program that doesn't calculate writes a workbook: a formula with no `<v>` has no value.
    // One that gives an empty string has its `<v>`, empty, and `t="str"`. C3 is the second cell of
    // a shared formula.
    python(
        &ctx,
        &[
            XLSX_HELPERS,
            r#"
rows = ('<row r="1">' + text("A1", "Item") + text("B1", "Amount") + text("C1", "Scaled") + '</row>'
        '<row r="2">' + text("A2", "A") + '<c r="B2"><v>10</v></c>'
        '<c r="C2"><f t="shared" ref="C2:C3" si="0">B2*10</f><v>100</v></c></row>'
        '<row r="3">' + text("A3", "B") + '<c r="B3"><v>20</v></c><c r="C3"><f t="shared" si="0"/><v>200</v></c></row>'
        '<row r="4">' + text("A4", "Total") + '<c r="B4"><f>SUM(B2:B3)</f><v>30</v></c></row>'
        '<row r="5">' + text("A5", "Double") + '<c r="B5"><f>B4*2</f></c></row>'
        '<row r="6">' + text("A6", "Blank text") + '<c r="B6" t="str"><f>""</f><v></v></c></row>')
make_xlsx("calc.xlsx", rows)
"#,
        ]
        .concat(),
    )
    .await;

    assert_eq!(
        read(&ctx, "calc.xlsx").await.unwrap(),
        "calc.xlsx: Excel workbook, 1 sheet: Data, 5 formulas, 1 without a value\n\n\
         ## Sheet: Data (5 data rows)\n\n\
         | Item | Amount | Scaled |\n\
         |---|---|---|\n\
         | A | 10 | 100 |\n\
         | B | 20 | 200 |\n\
         | Total | 30 |  |\n\
         | Double | [=B4*2, no value] |  |\n\
         | Blank text |  |  |\n\n"
    );
    assert_eq!(
        read_with(&ctx, json!({ "path": "calc.xlsx", "formulas": true }))
            .await
            .unwrap(),
        "calc.xlsx: Excel workbook, 1 sheet: Data, 5 formulas, 1 without a value\n\n\
         ## Sheet: Data (5 data rows)\n\n\
         | Item | Amount | Scaled |\n\
         |---|---|---|\n\
         | A | 10 | 100 [=B2*10] |\n\
         | B | 20 | 200 [=B3*10] |\n\
         | Total | 30 [=SUM(B2:B3)] |  |\n\
         | Double | [=B4*2, no value] |  |\n\
         | Blank text | [=\"\"] |  |\n\n"
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_formula_openpyxl_wrote_and_nobody_calculated_has_no_value_either() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // openpyxl writes an empty `<v></v>` with no type where it has no value: that is no value, as
    // it is only with `t="str"` that an empty `<v>` is an empty string.
    python(
        &ctx,
        r#"
import openpyxl

book = openpyxl.Workbook()
sheet = book.active
sheet.title = "Data"
for row in (["Item", "Amount"], ["A", 10], ["B", 20], ["Total", "=SUM(B2:B3)"]):
    sheet.append(row)
book.save("written.xlsx")
"#,
    )
    .await;

    let shown = "written.xlsx: Excel workbook, 1 sheet: Data, 1 formula, 1 without a value\n\n\
                 ## Sheet: Data (3 data rows)\n\n\
                 | Item | Amount |\n\
                 |---|---|\n\
                 | A | 10 |\n\
                 | B | 20 |\n\
                 | Total | [=SUM(B2:B3), no value] |\n\n";
    assert_eq!(read(&ctx, "written.xlsx").await.unwrap(), shown);
    assert_eq!(
        read_with(&ctx, json!({ "path": "written.xlsx", "formulas": true }))
            .await
            .unwrap(),
        shown
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_workbook_whose_main_part_has_another_name_has_its_formulas_read() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // The main part is the one `_rels/.rels` names, whatever it is called, and its relationships
    // are in a file named after it.
    python(
        &ctx,
        &[
            ZIP_HELPERS,
            XLSX_HELPERS,
            r#"
rows = ('<row r="1">' + text("A1", "Item") + text("B1", "Amount") + '</row>'
        '<row r="2">' + text("A2", "Sum") + '<c r="B2"><f>1+1</f><v>2</v></c></row>')
make_xlsx("usual.xlsx", rows)
rename_main("usual.xlsx", "renamed.xlsx", "xl/workbook.xml", "xl/book.xml")
"#,
        ]
        .concat(),
    )
    .await;

    assert_eq!(
        read_with(&ctx, json!({ "path": "renamed.xlsx", "formulas": true }))
            .await
            .unwrap(),
        "renamed.xlsx: Excel workbook, 1 sheet: Data, 1 formula, 0 without a value\n\n\
         ## Sheet: Data (1 data row)\n\n\
         | Item | Amount |\n\
         |---|---|\n\
         | Sum | 2 [=1+1] |\n\n"
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn with_rows_the_first_line_counts_the_formulas_of_the_rows_shown_and_says_so() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // Data has a formula in each of its rows 2 to 31, and a value for it in the even ones; Other has
    // one, with its value, in row 2. Data row N is row N + 1 of the sheet, and the header is shown.
    python(
        &ctx,
        &[
            XLSX_HELPERS,
            r#"
data = ('<row r="1">' + text("A1", "n") + text("B1", "double") + '</row>'
        + "".join(f'<row r="{i}"><c r="A{i}"><v>{i}</v></c><c r="B{i}"><f>A{i}*2</f>' + (f"<v>{2 * i}</v>" if i % 2 == 0 else "") + '</c></row>'
                  for i in range(2, 32)))
other = '<row r="1">' + text("A1", "x") + '</row><row r="2"><c r="A2"><f>1+1</f><v>2</v></c></row>'
make_xlsx("two.xlsx", data, more={"Other": other})
"#,
        ]
        .concat(),
    )
    .await;

    async fn first_line(ctx: &ToolContext, input: serde_json::Value) -> String {
        let text = read_with(ctx, input).await.unwrap();
        text.lines().next().unwrap().to_string()
    }
    assert_eq!(
        first_line(&ctx, json!({ "path": "two.xlsx" })).await,
        "two.xlsx: Excel workbook, 2 sheets: Data, Other, 31 formulas, 15 without a value"
    );
    assert_eq!(
        first_line(&ctx, json!({ "path": "two.xlsx", "rows": "10-12" })).await,
        "two.xlsx: Excel workbook, 2 sheets: Data, Other, 3 formulas in rows 10-12, 2 without a value"
    );
    assert_eq!(
        first_line(
            &ctx,
            json!({ "path": "two.xlsx", "rows": "10-12", "sheet": "Data" })
        )
        .await,
        "two.xlsx: Excel workbook, 2 sheets: Data, Other, 3 formulas in rows 10-12 of sheet Data, \
         2 without a value"
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_sheet_is_not_read_past_the_last_row_that_was_asked_for() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // Data rows 1 to 4000 have a formula; what follows them is not XML, a long way after the first
    // rows, so that only a reader that goes on to the end of the sheet sees it. The sheet says how
    // large it is, as Excel's do: openpyxl reads the whole of a sheet that does not.
    python(
        &ctx,
        &[
            XLSX_HELPERS,
            r#"
rows = ('<row r="1">' + text("A1", "n") + text("B1", "double") + '</row>'
        + "".join(f'<row r="{i}"><c r="A{i}"><v>{i}</v></c><c r="B{i}"><f>A{i}*2</f></c></row>' for i in range(2, 4002))
        + '<<<< what follows the last row that is asked for is not read')
make_xlsx("cut.xlsx", rows, head='<dimension ref="A1:B4001"/>')
"#,
        ]
        .concat(),
    )
    .await;

    assert_eq!(
        read_with(&ctx, json!({ "path": "cut.xlsx", "rows": "1-3" }))
            .await
            .unwrap(),
        "cut.xlsx: Excel workbook, 1 sheet: Data, 3 formulas in rows 1-3, 3 without a value\n\n\
         ## Sheet: Data (at least 3 data rows; showing 3 rows of rows 1-3)\n\n\
         | n | double |\n\
         |---|---|\n\
         | 2 | [=A2*2, no value] |\n\
         | 3 | [=A3*2, no value] |\n\
         | 4 | [=A4*2, no value] |\n\n"
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_sheet_with_more_text_than_can_be_shown_is_not_kept_whole_in_memory() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // 3000 rows of 1000 characters: more than the 2,000,000 that the reader writes. It stops at what it
    // can write, and says that there are at least as many rows as it saw, instead of keeping the whole
    // sheet to count its rows before it writes anything (a sheet of 300 MiB filled the memory).
    python(
        &ctx,
        &[
            XLSX_HELPERS,
            r#"
rows = ('<row r="1">' + text("A1", "text") + '</row>'
        + "".join('<row r="%d">' % i + text("A%d" % i, "x" * 1000) + '</row>' for i in range(2, 3002)))
make_xlsx("long.xlsx", rows)
"#,
        ]
        .concat(),
    )
    .await;

    let shown = read(&ctx, "long.xlsx").await.unwrap();
    assert!(
        shown.starts_with("long.xlsx: Excel workbook, 1 sheet: Data\n\n## Sheet: Data (at least "),
        "{}",
        &shown[..shown.len().min(200)]
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_sheet_that_is_not_shown_to_its_end_says_so_where_it_stops() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // The cells with a style and no value, which end each row, count in what is read and are not
    // written: the reader stops with room to spare for what it writes.
    let printed = python(
        &ctx,
        &[
            XLSX_HELPERS,
            r#"
import subprocess

def row(i):
    styled = "".join(f'<c r="{letter}{i}"/>' for letter in "BCDEFGHIJ")
    return f'<row r="{i}">' + text(f"A{i}", "x" * 1000) + styled + '</row>'

make_xlsx("long.xlsx", "".join(row(i) for i in range(1, 3001)))
shown = subprocess.run(["cedar-read-document", "--", "long.xlsx"], capture_output=True, text=True).stdout
print(shown.count("\n| xxx") < 2999, shown.splitlines()[-1])
"#,
        ]
        .concat(),
    )
    .await;

    assert_eq!(
        printed,
        "True [output stopped here; select a smaller part]\n"
    );
}

/// What the snippets about a chart sheet start with, after `CHART_HELPERS`: `chart_sheet_workbook(path,
/// chart)` writes a workbook of three sheets, `Data`, the chart sheet `Chart1` and `After`, whose chart
/// is the XML `chart`. openpyxl writes the chart sheet, but its chart without the numbers, which are in
/// the cells it points to; Excel saves them with the chart, as python-pptx does.
const CHART_SHEET_HELPERS: &str = r#"
import zipfile

import openpyxl
from openpyxl.chart import BarChart, Reference

def chart_sheet_workbook(path, chart):
    book = openpyxl.Workbook()
    data = book.active
    data.title = "Data"
    for row in (["Region", "2025"], ["North", 12], ["South", 34]):
        data.append(row)
    bars = BarChart()
    bars.add_data(Reference(data, min_col=2, min_row=1, max_row=3), titles_from_data=True)
    book.create_chartsheet("Chart1", 1).add_chart(bars)
    after = book.create_sheet("After")
    after.append(["Note"])
    after.append(["still read"])
    book.save("plain-" + path)
    with zipfile.ZipFile("plain-" + path) as source, zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as out:
        for item in source.infolist():
            out.writestr(item, chart if item.filename == "xl/charts/chart1.xml" else source.read(item))
"#;

/// The sheets of the workbook that `chart_sheet_workbook` writes, as they are read.
const DATA_SHEET: &str = "## Sheet: Data (2 data rows)\n\n\
                          | Region | 2025 |\n\
                          |---|---|\n\
                          | North | 12 |\n\
                          | South | 34 |\n\n";
const AFTER_SHEET: &str = "## Sheet: After (1 data row)\n\n\
                           | Note |\n\
                           |---|\n\
                           | still read |\n\n";
const CHART_SHEETS: &str = "chart.xlsx: Excel workbook, 3 sheets: Data, Chart1, After\n\n";

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_chart_sheet_is_shown_as_its_chart_and_the_sheets_after_it_are_read() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // A chart sheet, which Excel makes with Move Chart → New sheet, holds a chart and no cell. It is
    // read as its chart: its kind and title, then its numbers, as on a slide. It used to stop the
    // reading, with `'Chartsheet' object has no attribute 'iter_rows'`, and the sheets after it were
    // lost.
    python(
        &ctx,
        &[
            CHART_HELPERS,
            CHART_SHEET_HELPERS,
            r#"chart_sheet_workbook("chart.xlsx", chart_xml("Sales by region"))"#,
        ]
        .concat(),
    )
    .await;

    let chart = "## Sheet: Chart1 (chart sheet)\n\n\
                 [chart: column clustered, \"Sales by region\"]\n\
                 |  | 2025 |\n\
                 |---|---|\n\
                 | North | 12 |\n\
                 | South | 34 |\n\n";
    let whole = format!("{CHART_SHEETS}{DATA_SHEET}{chart}{AFTER_SHEET}");
    assert_eq!(read(&ctx, "chart.xlsx").await.unwrap(), whole);
    // The same with `formulas`, which a chart sheet has none of, and the chart sheet on its own, by its
    // name as the model writes it.
    assert_eq!(
        read_with(&ctx, json!({ "path": "chart.xlsx", "formulas": true }))
            .await
            .unwrap(),
        whole
    );
    assert_eq!(
        read_with(&ctx, json!({ "path": "chart.xlsx", "sheet": "chart1" }))
            .await
            .unwrap(),
        format!("{CHART_SHEETS}{chart}")
    );
    // The chart as openpyxl wrote it holds no number, not even the name of its series: they are in the
    // cells it points to. That is said, and there is no empty table under it.
    assert_eq!(
        read_with(
            &ctx,
            json!({ "path": "plain-chart.xlsx", "sheet": "Chart1" })
        )
        .await
        .unwrap(),
        format!(
            "plain-{CHART_SHEETS}## Sheet: Chart1 (chart sheet)\n\n\
             [chart: column clustered, its numbers are not saved with it]\n\n"
        )
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_chart_sheet_whose_numbers_cannot_be_read_is_a_line_and_the_reading_goes_on() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    python(
        &ctx,
        &[
            CHART_HELPERS,
            CHART_SHEET_HELPERS,
            r#"
def too_many(root):
    next(root.iter(f"{{{C}}}val")).find(f".//{{{C}}}ptCount").set("val", "2000000000")

chart_sheet_workbook("chart.xlsx", chart_xml("Sales by region", too_many))
"#,
        ]
        .concat(),
    )
    .await;

    assert_eq!(
        read(&ctx, "chart.xlsx").await.unwrap(),
        format!(
            "{CHART_SHEETS}{DATA_SHEET}\
             ## Sheet: Chart1 (chart sheet)\n\n\
             [chart: column clustered, \"Sales by region\", its numbers could not be read]\n\n\
             {AFTER_SHEET}\n[warnings]\n\
             a chart's numbers could not be read (a chart has '2000000000' points, which is not between 0 and 1048576)"
        )
    );
}

// -- what `read_document` shows of a PowerPoint presentation -------------------------------------

/// What the presentation snippets start with: what making a chart takes, and `title_slide(title)`,
/// which makes a presentation of one slide with that title and gives back both.
const PPTX_HELPERS: &str = r#"
from pptx import Presentation
from pptx.chart.data import BubbleChartData, CategoryChartData, XyChartData
from pptx.enum.chart import XL_CHART_TYPE
from pptx.util import Inches

def title_slide(title):
    deck = Presentation()
    slide = deck.slides.add_slide(deck.slide_layouts[5])
    slide.shapes.title.text = title
    return deck, slide
"#;

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn the_text_of_grouped_shapes_and_the_data_of_a_chart_are_read_with_the_rest_of_a_slide() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // A group is read in the place of the group, and a group in a group too. A chart is its title
    // and its numbers, which are what the agent can use of it: a series to a column, a category
    // to a row, and nothing where a series has no value.
    python(
        &ctx,
        &[
            PPTX_HELPERS,
            r#"
deck, slide = title_slide("Report")
slide.shapes.add_textbox(0, 0, Inches(2), Inches(1)).text_frame.text = "plain box"
group = slide.shapes.add_group_shape()
group.shapes.add_textbox(0, 0, Inches(2), Inches(1)).text_frame.text = "in a group"
inner = group.shapes.add_group_shape()
inner.shapes.add_textbox(0, 0, Inches(2), Inches(1)).text_frame.text = "in a group in a group"
data = CategoryChartData()
data.categories = ["North", "South"]
data.add_series("2025", (12, 34))
data.add_series("2026", (15, None))
chart = slide.shapes.add_chart(XL_CHART_TYPE.COLUMN_CLUSTERED, 0, 0, Inches(3), Inches(3), data).chart
chart.has_title = True
chart.chart_title.text_frame.text = "Sales by region"
deck.save("deck.pptx")
"#,
        ]
        .concat(),
    )
    .await;

    assert_eq!(
        read(&ctx, "deck.pptx").await.unwrap(),
        "deck.pptx: PowerPoint, 1 slide\n\n\
         --- slide 1: Report ---\n\
         - plain box\n\
         - in a group\n\
         - in a group in a group\n\
         [chart: column clustered, \"Sales by region\"]\n\
         |  | 2025 | 2026 |\n\
         |---|---|---|\n\
         | North | 12 | 15 |\n\
         | South | 34 |  |\n"
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_chart_python_pptx_does_not_know_does_not_stop_the_reading_of_the_slide() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // python-pptx has no 3D bar chart, nor a 3D pie, a stock chart or a surface chart, and raises
    // on them. A chart is read from its own XML, whatever the kind of its plot, and what follows it
    // on the slide is read. The 3D chart is made by renaming the plot of an ordinary one.
    python(
        &ctx,
        &[
            PPTX_HELPERS,
            r#"
deck, slide = title_slide("Report")
data = CategoryChartData()
data.categories = ["North", "South"]
data.add_series("2025", (12, 34))
frame = slide.shapes.add_chart(XL_CHART_TYPE.COLUMN_CLUSTERED, 0, 0, Inches(3), Inches(3), data)
frame.chart.has_title = True
frame.chart.chart_title.text_frame.text = "Sales"
for plot in frame.chart_part._element.iter("{http://schemas.openxmlformats.org/drawingml/2006/chart}barChart"):
    plot.tag = "{http://schemas.openxmlformats.org/drawingml/2006/chart}bar3DChart"
slide.shapes.add_textbox(0, 0, Inches(2), Inches(1)).text_frame.text = "after the chart"
deck.save("three.pptx")
"#,
        ]
        .concat(),
    )
    .await;

    assert_eq!(
        read(&ctx, "three.pptx").await.unwrap(),
        "three.pptx: PowerPoint, 1 slide\n\n\
         --- slide 1: Report ---\n\
         [chart: 3D column clustered, \"Sales\"]\n\
         |  | 2025 |\n\
         |---|---|\n\
         | North | 12 |\n\
         | South | 34 |\n\
         - after the chart\n"
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn the_points_of_a_scatter_or_bubble_chart_come_with_their_x_and_their_size() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // A point is a row, whatever series it is in: its x, its y, and for a bubble its size.
    python(
        &ctx,
        &[
            PPTX_HELPERS,
            r#"
deck, slide = title_slide("Points")
scatter = XyChartData()
boys = scatter.add_series("Boys")
boys.add_data_point(1.5, 30)
boys.add_data_point(2, 33)
scatter.add_series("Girls").add_data_point(1.5, 28)
frame = slide.shapes.add_chart(XL_CHART_TYPE.XY_SCATTER, 0, 0, Inches(3), Inches(3), scatter)
frame.chart.has_title = True
frame.chart.chart_title.text_frame.text = "Height by age"
bubbles = BubbleChartData()
cities = bubbles.add_series("Cities")
cities.add_data_point(1, 2, 10)
cities.add_data_point(3, 4, 20)
slide.shapes.add_chart(XL_CHART_TYPE.BUBBLE, 0, 0, Inches(3), Inches(3), bubbles)
deck.save("points.pptx")
"#,
        ]
        .concat(),
    )
    .await;

    assert_eq!(
        read(&ctx, "points.pptx").await.unwrap(),
        "points.pptx: PowerPoint, 1 slide\n\n\
         --- slide 1: Points ---\n\
         [chart: scatter, \"Height by age\"]\n\
         | series | x | y |\n\
         |---|---|---|\n\
         | Boys | 1.5 | 30 |\n\
         | Boys | 2 | 33 |\n\
         | Girls | 1.5 | 28 |\n\
         [chart: bubble]\n\
         | series | x | y | size |\n\
         |---|---|---|---|\n\
         | Cities | 1 | 2 | 10 |\n\
         | Cities | 3 | 4 | 20 |\n"
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_number_of_a_chart_is_shown_without_the_noise_of_floating_point() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // Excel stores 8.2 that it calculated as 8.200000000000001, and shows 8.2.
    python(
        &ctx,
        &[
            PPTX_HELPERS,
            r#"
deck, slide = title_slide("Noise")
data = CategoryChartData()
data.categories = ["1st", "2nd"]
data.add_series("Sales", (8.200000000000001, 3))
slide.shapes.add_chart(XL_CHART_TYPE.COLUMN_CLUSTERED, 0, 0, Inches(3), Inches(3), data)
deck.save("noise.pptx")
"#,
        ]
        .concat(),
    )
    .await;

    assert_eq!(
        read(&ctx, "noise.pptx").await.unwrap(),
        "noise.pptx: PowerPoint, 1 slide\n\n\
         --- slide 1: Noise ---\n\
         [chart: column clustered]\n\
         |  | Sales |\n\
         |---|---|\n\
         | 1st | 8.2 |\n\
         | 2nd | 3 |\n"
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_chart_whose_numbers_are_out_of_bounds_is_shown_without_them_and_the_reading_goes_on() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // The number of points of a chart and the position of each are in the file, and a file can
    // say 2,000,000,000: a list that long would fill the sandbox's memory. A chart of an ordinary
    // size is read, even where the file counts more points than it has, as Excel does for the
    // empty ones at the end of a series. What follows the chart is read in every case.
    python(
        &ctx,
        &[
            PPTX_HELPERS,
            r#"
import copy

from lxml import etree

NS = "{http://schemas.openxmlformats.org/drawingml/2006/chart}"

def make(name, change, levels=False, series=1):
    deck, slide = title_slide("Case")
    data = CategoryChartData()
    if levels:
        for year in ("2025", "2026"):
            data.add_category(year).add_sub_category("Q1")
    else:
        data.categories = ["North", "South"]
    for n in range(series):
        data.add_series(str(2025 + n), (12, 34))
    frame = slide.shapes.add_chart(XL_CHART_TYPE.COLUMN_CLUSTERED, 0, 0, Inches(3), Inches(3), data)
    frame.chart.has_title = True
    frame.chart.chart_title.text_frame.text = "Sales"
    change(frame.chart_part._element)
    slide.shapes.add_textbox(0, 0, Inches(2), Inches(1)).text_frame.text = "after the chart"
    deck.save(name)

def one_long_and_many_short(root):
    # What the points of the series add up to is a million and some; the table that shows them has a
    # row for each point of the longest and a column for each series: twenty billion cells.
    first = next(root.iter(NS + "ser"))
    first.find(f"{NS}val").find(f".//{NS}ptCount").set("val", "1048576")
    short = etree.fromstring(f'<c:ser xmlns:c="{NS[1:-1]}"><c:val><c:numRef><c:f>x</c:f><c:numCache>'
                             '<c:ptCount val="1"/><c:pt idx="0"><c:v>1</c:v></c:pt></c:numCache></c:numRef></c:val></c:ser>')
    for _ in range(20000):
        first.addnext(copy.deepcopy(short))

def many_levels(root):
    # The labels of each level are a list as long as the chart says it has points.
    cache = next(root.iter(NS + "multiLvlStrCache"))
    cache.find(f"{NS}ptCount").set("val", "1048576")
    for _ in range(20000):
        etree.SubElement(cache, NS + "lvl")

values = lambda root: next(root.iter(NS + "val"))
make("count.pptx", lambda root: values(root).find(f".//{NS}ptCount").set("val", "2000000000"))
make("far.pptx", lambda root: values(root).find(f".//{NS}pt").set("idx", "2000000000"))
make("negative.pptx", lambda root: values(root).find(f".//{NS}pt").set("idx", "-1"))
make("text.pptx", lambda root: values(root).find(f".//{NS}pt").set("idx", "first"))
make("levels.pptx", lambda root: next(root.iter(NS + "multiLvlStrCache")).find(f"{NS}ptCount").set("val", "2000000000"), levels=True)
make("words.pptx", lambda root: values(root).find(f".//{NS}ptCount").set("val", "many"))
make("series.pptx", lambda root: [v.find(f".//{NS}ptCount").set("val", "1000000") for v in root.iter(NS + "val")], series=8)
make("table.pptx", one_long_and_many_short)
make("deep.pptx", many_levels, levels=True)
make("more.pptx", lambda root: [c.set("val", "4") for c in root.iter(NS + "ptCount")])
"#,
        ]
        .concat(),
    )
    .await;

    let unreadable = |name: &str, why: &str| {
        format!(
            "{name}: PowerPoint, 1 slide\n\n--- slide 1: Case ---\n\
             [chart: column clustered, \"Sales\", its numbers could not be read]\n\
             - after the chart\n\n[warnings]\n\
             a chart's numbers could not be read ({why})"
        )
    };
    let points = |n: &str| format!("a chart has {n} points, which is not between 0 and 1048576");
    let position = |at: &str| {
        format!("a point of a chart has the position {at}, which is not between 0 and 1048575")
    };
    for (name, why) in [
        ("count.pptx", points("'2000000000'")),
        ("words.pptx", points("'many'")),
        ("far.pptx", position("'2000000000'")),
        ("negative.pptx", position("'-1'")),
        ("text.pptx", position("'first'")),
        ("levels.pptx", points("'2000000000'")),
        (
            "series.pptx",
            "the series of a chart have more than 4194304 points between them".to_string(),
        ),
        (
            "table.pptx",
            "a chart of 20001 series of up to 1048576 points would make a table of more than 4194304 cells"
                .to_string(),
        ),
        (
            "deep.pptx",
            "the series of a chart have more than 4194304 points between them".to_string(),
        ),
    ] {
        assert_eq!(
            read(&ctx, name).await.unwrap(),
            unreadable(name, &why),
            "{name}"
        );
    }
    // Four points counted, two there: the two empty ones come out as empty rows.
    assert_eq!(
        read(&ctx, "more.pptx").await.unwrap(),
        "more.pptx: PowerPoint, 1 slide\n\n\
         --- slide 1: Case ---\n\
         [chart: column clustered, \"Sales\"]\n\
         |  | 2025 |\n\
         |---|---|\n\
         | North | 12 |\n\
         | South | 34 |\n\
         |  |  |\n\
         |  |  |\n\
         - after the chart\n"
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn categories_on_two_levels_are_read_with_both() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    python(
        &ctx,
        &[
            PPTX_HELPERS,
            r#"
deck, slide = title_slide("Quarters")
data = CategoryChartData()
for year in ("2025", "2026"):
    category = data.add_category(year)
    for quarter in ("Q1", "Q2"):
        category.add_sub_category(quarter)
data.add_series("Sales", (1, 2, 3, 4))
slide.shapes.add_chart(XL_CHART_TYPE.COLUMN_CLUSTERED, 0, 0, Inches(3), Inches(3), data)
deck.save("quarters.pptx")
"#,
        ]
        .concat(),
    )
    .await;

    assert_eq!(
        read(&ctx, "quarters.pptx").await.unwrap(),
        "quarters.pptx: PowerPoint, 1 slide\n\n\
         --- slide 1: Quarters ---\n\
         [chart: column clustered]\n\
         |  | Sales |\n\
         |---|---|\n\
         | 2025 > Q1 | 1 |\n\
         | 2025 > Q2 | 2 |\n\
         | 2026 > Q1 | 3 |\n\
         | 2026 > Q2 | 4 |\n"
    );
}

// -- reading on where a result was cut ----------------------------------------------------------

/// Where the text of a result that was cut ends, and the numbers that its last line gives: how many
/// bytes of the text were shown so far, how long the text is, and where to read on from.
fn cut_marker(result: &str) -> Option<(usize, usize, usize, usize)> {
    let end = result.rfind("[cut here: ")?;
    let numbers: Vec<usize> = result[end..]
        .split(|c: char| !c.is_ascii_digit())
        .filter(|digits| !digits.is_empty())
        .map(|digits| digits.parse().unwrap())
        .collect();
    Some((end, numbers[0], numbers[1], numbers[2]))
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_word_document_longer_than_one_result_is_read_to_the_end_by_reading_on_where_it_was_cut()
{
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // 1,300 paragraphs of some 80 bytes, which are about three times what a result holds, and a note
    // that is written after them all, so that only the last piece of the text has it.
    python(
        &ctx,
        &[
            WORD_HELPERS,
            r#"
paragraphs = "".join(pxml(f"Paragraph {i:04} of the document, long enough to look like a real one: é à ç.") for i in range(1300))
body = paragraphs + '<w:p><w:r><w:t>The end</w:t></w:r><w:r><w:footnoteReference w:id="1"/></w:r></w:p>'
note = ('<w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>'
        '<w:footnote w:id="1">' + pxml("A note that only the last piece has") + '</w:footnote>')
make_docx("long.docx", body, {"footnotes": note})
"#,
        ]
        .concat(),
    )
    .await;

    // The whole text, with room for all of it, and then a piece at a time as the model reads it.
    let mut room = sb.ctx();
    room.max_output = 10_000_000;
    let whole = read(&room, "long.docx").await.unwrap();
    let mut pieces = Vec::new();
    let mut from = 0;
    loop {
        let input = if from == 0 {
            json!({ "path": "long.docx" })
        } else {
            json!({ "path": "long.docx", "from": from })
        };
        let got = read_with(&ctx, input).await.unwrap();
        let Some((end, shown, total, resume)) = cut_marker(&got) else {
            pieces.push(got);
            break;
        };
        // What it says is shown so far is what came before it, and what it is to be read from.
        assert_eq!(
            (shown, total, resume),
            (from + end, whole.len(), from + end)
        );
        pieces.push(got[..end].to_string());
        from = resume;
    }

    assert!(pieces.len() >= 3, "{}", pieces.len());
    assert!(pieces.iter().all(|piece| piece.len() <= 32_768));
    assert_eq!(pieces.concat(), whole);
    assert!(!pieces[0].contains("only the last piece has"));
    assert!(pieces
        .last()
        .unwrap()
        .contains("[^1]: A note that only the last piece has"));
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_from_past_the_end_says_how_long_the_text_is_and_one_inside_a_character_starts_at_the_next(
) {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // The same for every format: the text is what the command writes, whatever it read.
    python(
        &ctx,
        r#"open("t.csv", "w", encoding="utf-8").write("name,city\nZoé,Paris\nÉlodie,Lyon\n")"#,
    )
    .await;

    let whole = read(&ctx, "t.csv").await.unwrap();
    let at = whole.find('é').unwrap();
    // The second byte of the character is not where a text can start: it starts after the character.
    assert_eq!(
        read_with(&ctx, json!({ "path": "t.csv", "from": at + 1 }))
            .await
            .unwrap(),
        whole[at + 2..]
    );
    let length = whole.len();
    for from in [length, length + 10] {
        assert_eq!(
            read_with(&ctx, json!({ "path": "t.csv", "from": from }))
                .await
                .unwrap_err(),
            format!("from {from} is at or past the end of the text, which is {length} bytes long")
        );
    }
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_table_row_deleted_as_a_tracked_change_is_marked_and_counted_once() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // Word marks a whole deleted row on the row itself, in w:trPr, and may leave the text in its
    // cells unmarked. The row is shown as deleted and counted, so it is not read as if it stayed.
    python(
        &ctx,
        &[
            WORD_HELPERS,
            r#"
body = ('<w:tbl>'
        '<w:tr><w:tc>' + pxml("keep") + '</w:tc></w:tr>'
        '<w:tr><w:trPr><w:del w:id="1" w:author="Alice" w:date="2026-12-01T10:00:00Z"/></w:trPr>'
        '<w:tc>' + pxml("gone") + '</w:tc></w:tr>'
        '</w:tbl>')
make_docx("row.docx", body)
"#,
        ]
        .concat(),
    )
    .await;

    let out = read(&ctx, "row.docx").await.unwrap();
    assert!(
        out.starts_with("row.docx: Word document, 1 table, 1 tracked change (by Alice)"),
        "{out}"
    );
    assert!(out.contains("| keep |"), "{out}");
    assert!(out.contains("| [deleted by Alice: gone] |"), "{out}");
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn the_dates_of_a_chart_are_shown_as_dates_not_serial_numbers() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // A category axis of dates is a number cache with a date format; the numbers are Excel serial
    // days, shown as the dates they stand for, not as 45292 and 45323.
    python(
        &ctx,
        &[
            PPTX_HELPERS,
            r#"
from datetime import date
deck, slide = title_slide("Dates")
data = CategoryChartData()
data.categories = [date(2024, 1, 1), date(2024, 2, 1)]
data.add_series("Rev", (10, 20))
slide.shapes.add_chart(XL_CHART_TYPE.COLUMN_CLUSTERED, 0, 0, Inches(3), Inches(3), data)
deck.save("dates.pptx")
"#,
        ]
        .concat(),
    )
    .await;

    assert_eq!(
        read(&ctx, "dates.pptx").await.unwrap(),
        "dates.pptx: PowerPoint, 1 slide\n\n\
         --- slide 1: Dates ---\n\
         [chart: column clustered]\n\
         |  | Rev |\n\
         |---|---|\n\
         | 2024-01-01 | 10 |\n\
         | 2024-02-01 | 20 |\n"
    );
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn trailing_empty_cells_from_a_far_format_do_not_cut_a_sheet_short() {
    let sb = Sandboxed::new().await;
    let ctx = sb.ctx();
    // A formatted but empty cell in the last column (XFD) makes openpyxl report that many trailing
    // empty cells on every row. They are trimmed from what is shown, and must not use up the budget,
    // or a sheet of a hundred short rows would stop after a handful.
    python(
        &ctx,
        r#"
from openpyxl import Workbook
from openpyxl.styles import Font

wb = Workbook()
ws = wb.active
ws.title = "Wide"
ws.cell(row=1, column=1, value="id")
ws.cell(row=1, column=16384).font = Font(bold=True)
for i in range(1, 101):
    ws.cell(row=i + 1, column=1, value=f"r{i}")
    ws.cell(row=i + 1, column=16384).font = Font(bold=True)
wb.save("wide.xlsx")
"#,
    )
    .await;

    let out = read(&ctx, "wide.xlsx").await.unwrap();
    assert!(out.contains("## Sheet: Wide (100 data rows)"), "{out}");
    assert!(out.contains("| r100 |"), "{out}");
    assert!(!out.contains("stopped here"), "{out}");
}
