//! `read_document`: extracts the text of a PDF, Word, Excel, PowerPoint, CSV, or HTML file in the
//! workspace.
//!
//! The extraction happens inside the sandbox, through the `cedar-read-document` command that the
//! sandbox image ships (`sandbox/read_document.py`, built on pypdf, openpyxl, python-pptx, and the
//! `cedar_office` package that opens Office documents with limits and reads Word text, formulas and
//! charts).

use super::{shell_quote, stderr_text, Tool, ToolContext};
use crate::sandbox::ExecOutput;
use anyhow::{anyhow, bail, Result};
use async_trait::async_trait;
use serde_json::{json, Value};

/// The extractor command in the sandbox image.
const READER: &str = "cedar-read-document";

/// The reader contract this cedar needs for the formats whose reading has grown: Word, Excel and
/// PowerPoint. It is sent as `--min-contract` for those files only, so a PDF, a CSV or a web page
/// still reads on an older image. Keep it in step with `CONTRACT` in `sandbox/read_document.py`.
const CONTRACT: u32 = 1;

/// Whether a path names an Office file, by its extension: the files the version guard covers. The
/// reader itself still decides the real format from the content; this only chooses when to send
/// `--min-contract`, so a file with one of these extensions that cedar cannot read gets the reader's
/// own message, and a mislabelled Office file is read without the guard.
fn is_office(path: &str) -> bool {
    let ext = match path.rsplit_once('.') {
        Some((_, ext)) => ext.to_ascii_lowercase(),
        None => return false,
    };
    matches!(
        ext.as_str(),
        "docx" | "docm" | "dotx" | "dotm" | "xlsx" | "xlsm" | "xltx" | "xltm" | "xlsb" | "pptx"
            | "pptm" | "potx" | "potm"
    )
}

pub struct ReadDocument;

#[async_trait]
impl Tool for ReadDocument {
    fn name(&self) -> &str {
        "read_document"
    }

    fn description(&self) -> &str {
        "Extract the text of a document in the workspace: PDF (.pdf), Word (.docx), Excel \
         (.xlsx, .xlsm), PowerPoint (.pptx), CSV/TSV, or HTML. Tables come back as Markdown tables. \
         A Word document comes with its headers, footers, notes and text boxes, and with its \
         tracked changes and comments marked where they are, each with its author. Use `pages` to \
         read part of a long PDF or deck, `sheet` and `rows` for a large spreadsheet or CSV, and \
         `formulas` to see the formulas of a spreadsheet. A result that is too long is cut at the \
         end of a line and ends with `[cut here: …]`, which gives the `from` to read on with: call \
         again with the same arguments and that `from`. For plain text files, use read_file."
    }

    fn schema(&self) -> Value {
        json!({ "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "The document, relative to /workspace." },
                    "pages": { "type": "string",
                               "description": "PDF pages or PowerPoint slides to read, 1-based: \"3\", \"2-5\", or \"1,4-6\". Default all." },
                    "sheet": { "type": "string",
                               "description": "Excel sheet to read. Default all sheets." },
                    "rows": { "type": "string",
                              "description": "Spreadsheet or CSV data rows to read, 1-based, like pages. The header row is always shown. Default all." },
                    "formulas": { "type": "boolean",
                                  "description": "Excel only: show the formula of each cell next to its value, as 30 [=SUM(B2:B3)]. A formula that has no value yet is always shown, as [=B4*2, no value]. Default false." },
                    "from": { "type": "integer",
                              "description": "Where to read on when the last result was cut: the number it gave." }
                },
                "required": ["path"] })
    }

    async fn call(&self, ctx: &ToolContext, input: &Value) -> Result<String> {
        let req = parse_input(input)?;
        let out = ctx
            .sandbox
            .exec(&read_command(&req), ctx.timeout, ctx.max_output)
            .await?;
        let stderr = stderr_text(&out, ctx.max_output);
        match out.exit_code {
            Some(0) => {}
            Some(124) => bail!(
                "reading {} timed out after {}s; read fewer pages or rows (from does not shorten it: \
                 the document is read from its start each time)",
                req.path,
                ctx.timeout.as_secs()
            ),
            Some(127) => bail!(
                "the sandbox image has no `{READER}` command; rebuild it from sandbox/Dockerfile ({stderr})"
            ),
            Some(_) if is_office(req.path) && stderr.contains("unrecognized arguments") => bail!(
                "the sandbox image's `{READER}` is older than this cedar and cannot read Word, Excel \
                 or PowerPoint files fully; use the current cedar-sandbox image, or rebuild yours \
                 from sandbox/Dockerfile ({stderr})"
            ),
            Some(_) => bail!("{stderr}"),
            None => bail!("reading {} was terminated by a signal", req.path),
        }
        let mut text = shown(&out, req.from, ctx.max_output);
        if !stderr.is_empty() {
            text.push_str("\n[warnings]\n");
            text.push_str(&stderr);
        }
        Ok(text)
    }
}

#[derive(Debug, PartialEq)]
struct Request<'a> {
    path: &'a str,
    pages: Option<String>,
    sheet: Option<String>,
    rows: Option<String>,
    formulas: bool,
    /// How many bytes of the text come before what is wanted: where the last result was cut.
    from: usize,
}

/// The text that the command wrote, as the model is given it: all of it if it fits in `max` bytes. If
/// it does not, the lines that fit, then a note that says how far the text was shown and what `from`
/// reads on with. The numbers count from the start of the whole text, of which the command left out
/// the first `from` bytes.
fn shown(out: &ExecOutput, from: usize, max: usize) -> String {
    let fits = &out.stdout[..out.stdout.len().min(max)];
    if out.stdout_total <= fits.len() {
        return String::from_utf8_lossy(fits).into_owned();
    }
    let kept = cut_at(fits);
    let (total, resume) = (from + out.stdout_total, from + kept);
    let mut text = String::from_utf8_lossy(&fits[..kept]).into_owned();
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&format!(
        "[cut here: {resume} of {total} bytes shown so far; to read on, call read_document again \
         with the same arguments and from: {resume}]"
    ));
    text
}

/// How many bytes of `fits`, the start of what the command wrote, to keep when the rest could not be
/// given: up to the end of the last line in it, so that what is read on from there starts a line; if
/// it has no end of line, up to the end of the last whole character. Never none of it, so that
/// reading on always goes forward.
fn cut_at(fits: &[u8]) -> usize {
    let kept = match fits.iter().rposition(|&byte| byte == b'\n') {
        Some(end) => end + 1,
        None => std::str::from_utf8(fits).map_or_else(|e| e.valid_up_to(), |text| text.len()),
    };
    if kept == 0 {
        fits.len()
    } else {
        kept
    }
}

/// What `from` must be.
const FROM: &str = "from must be the number of bytes that a cut result gave, such as 4096";

/// Where to read on: the number that the last result that was cut gave, as a number or as a string of
/// digits, which a model writes as often. Nothing, or an empty string, is the start. Anything else is
/// an error that says what it must be, and not a `from` that is ignored, which would read the first
/// piece again.
fn from_param(input: &Value) -> Result<usize> {
    match &input["from"] {
        Value::Null => Ok(0),
        Value::Number(n) => n
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(|| anyhow!(FROM)),
        Value::String(text) => match text.trim() {
            "" => Ok(0),
            digits if digits.bytes().all(|byte| byte.is_ascii_digit()) => {
                digits.parse().map_err(|_| anyhow!(FROM))
            }
            _ => bail!(FROM),
        },
        _ => bail!(FROM),
    }
}

/// What a range of pages or rows must be.
const RANGE: &str = "a string such as \"3\" or \"2-5\", or a number";

/// A string, or a number, which is that page, that row, or the sheet that has it for a name: a
/// model asks for page 3 with `3` as often as with `"3"`. Anything else is an error that says what
/// the argument must be, not an ignored argument that would give it every page when it asked for
/// one.
fn text_param(input: &Value, name: &str, must_be: &str) -> Result<Option<String>> {
    match &input[name] {
        Value::Null => Ok(None),
        Value::String(text) => Ok(Some(text.trim().to_string()).filter(|text| !text.is_empty())),
        Value::Number(n) => Ok(Some(n.to_string())),
        _ => bail!("{name} must be {must_be}"),
    }
}

fn parse_input(input: &Value) -> Result<Request<'_>> {
    let path = input["path"]
        .as_str()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .ok_or_else(|| anyhow!("missing path"))?;
    if path.contains('\0') {
        bail!("path must not contain NUL bytes");
    }
    let pages = text_param(input, "pages", RANGE)?;
    let sheet = text_param(input, "sheet", "the name of a sheet")?;
    let rows = text_param(input, "rows", RANGE)?;
    for (name, range) in [("pages", &pages), ("rows", &rows)] {
        if let Some(r) = range {
            check_range(r).map_err(|e| anyhow!("invalid {name} {r:?}: {e}"))?;
        }
    }
    let formulas = match &input["formulas"] {
        Value::Null => false,
        Value::Bool(on) => *on,
        _ => bail!("formulas must be true or false"),
    };
    Ok(Request {
        path,
        pages,
        sheet,
        rows,
        formulas,
        from: from_param(input)?,
    })
}

/// `N`, `N-M`, `N-` and comma-separated lists of those, with 1-based N <= M.
fn check_range(spec: &str) -> Result<()> {
    for part in spec.split(',').map(str::trim) {
        let (a, b) = match part.split_once('-') {
            Some((a, b)) => (a.trim(), Some(b.trim())),
            None => (part, None),
        };
        let start: u64 = a
            .parse()
            .map_err(|_| anyhow!("use forms like 3, 2-5, or 1,4-6"))?;
        if start == 0 {
            bail!("numbers start at 1");
        }
        if let Some(b) = b.filter(|b| !b.is_empty()) {
            let end: u64 = b
                .parse()
                .map_err(|_| anyhow!("use forms like 3, 2-5, or 1,4-6"))?;
            if end < start {
                bail!("{start}-{end} is backwards");
            }
        }
    }
    Ok(())
}

fn read_command(req: &Request<'_>) -> String {
    let mut cmd = READER.to_string();
    let from = (req.from > 0).then(|| req.from.to_string());
    for (flag, value) in [
        ("--pages", &req.pages),
        ("--sheet", &req.sheet),
        ("--rows", &req.rows),
        ("--from", &from),
    ] {
        if let Some(v) = value {
            cmd.push_str(&format!(" {flag} {}", shell_quote(v)));
        }
    }
    if req.formulas {
        cmd.push_str(" --formulas");
    }
    if is_office(req.path) {
        cmd.push_str(&format!(" --min-contract {CONTRACT}"));
    }
    cmd.push_str(" -- ");
    cmd.push_str(&shell_quote(req.path));
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_is_trimmed_and_optional_fields_dropped_when_blank() {
        let input = json!({ "path": " report.pdf ", "pages": "", "sheet": " Q3 " });
        assert_eq!(
            parse_input(&input).unwrap(),
            Request {
                path: "report.pdf",
                pages: None,
                sheet: Some("Q3".to_string()),
                rows: None,
                formulas: false,
                from: 0
            }
        );
    }

    #[test]
    fn bad_input_is_rejected() {
        let err = |v: Value| parse_input(&v).unwrap_err().to_string();
        assert_eq!(err(json!({})), "missing path");
        assert!(err(json!({ "path": "a\0b" })).contains("NUL"));
        assert!(err(json!({ "path": "a.pdf", "pages": "x" })).contains("invalid pages"));
        assert!(err(json!({ "path": "a.pdf", "pages": "0" })).contains("start at 1"));
        assert!(err(json!({ "path": "a.csv", "rows": "5-2" })).contains("backwards"));
    }

    #[test]
    fn ranges_accept_single_spans_open_ends_and_lists() {
        for ok in ["3", "2-5", "1,4-6", "10-", " 1 - 2 , 7 "] {
            assert!(check_range(ok).is_ok(), "{ok}");
        }
        for bad in ["", "a", "1-b", "-3", "0-2", "1,,2"] {
            assert!(check_range(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_command_quotes_every_argument() {
        let req = Request {
            path: "it's.xlsx",
            pages: None,
            sheet: Some("Q3 $(x)".to_string()),
            rows: Some("1-10".to_string()),
            formulas: true,
            from: 0,
        };
        assert_eq!(
            read_command(&req),
            "cedar-read-document --sheet 'Q3 $(x)' --rows '1-10' --formulas --min-contract 1 -- 'it'\\''s.xlsx'"
        );
        let req = Request {
            path: "a.pdf",
            pages: Some("2".to_string()),
            sheet: None,
            rows: None,
            formulas: false,
            from: 0,
        };
        assert_eq!(
            read_command(&req),
            "cedar-read-document --pages '2' -- 'a.pdf'"
        );
    }

    #[test]
    fn from_is_the_number_of_bytes_that_a_cut_result_gave() {
        let from = |v: Value| parse_input(&json!({ "path": "a.docx", "from": v })).map(|r| r.from);
        assert_eq!(from(json!(4096)).unwrap(), 4096);
        assert_eq!(from(json!(" 120 ")).unwrap(), 120);
        assert_eq!(from(json!("")).unwrap(), 0);
        assert_eq!(from(json!(0)).unwrap(), 0);
        assert_eq!(parse_input(&json!({ "path": "a.docx" })).unwrap().from, 0);
        for bad in [
            json!(-1),
            json!(1.5),
            json!("x"),
            json!("-3"),
            json!("+3"),
            json!(true),
            json!([4096]),
        ] {
            assert_eq!(
                from(bad.clone()).unwrap_err().to_string(),
                "from must be the number of bytes that a cut result gave, such as 4096",
                "{bad}"
            );
        }
    }

    #[test]
    fn the_command_says_where_to_read_on() {
        let req = Request {
            path: "a.docx",
            pages: None,
            sheet: None,
            rows: Some("1-10".to_string()),
            formulas: false,
            from: 4096,
        };
        assert_eq!(
            read_command(&req),
            "cedar-read-document --rows '1-10' --from '4096' --min-contract 1 -- 'a.docx'"
        );
    }

    #[test]
    fn office_files_carry_the_version_the_reader_must_meet() {
        assert!(is_office("a.docx") && is_office("B.XLSX") && is_office("c.pptm"));
        assert!(!is_office("a.pdf") && !is_office("a.csv") && !is_office("README"));
        let docx = Request {
            path: "a.docx",
            pages: None,
            sheet: None,
            rows: None,
            formulas: false,
            from: 0,
        };
        assert_eq!(read_command(&docx), "cedar-read-document --min-contract 1 -- 'a.docx'");
        let pdf = Request { path: "a.pdf", ..docx };
        assert!(!read_command(&pdf).contains("--min-contract"));
    }

    #[test]
    fn a_cut_falls_at_the_end_of_the_last_whole_line_or_else_of_a_character() {
        // Of "ab\ncd\ne", the last line that ended is "cd".
        assert_eq!(cut_at(b"ab\ncd\ne"), 6);
        assert_eq!(cut_at(b"ab\ncd\n"), 6);
        // No line ends: the last whole character does. "é" is two bytes, and the second "é" is cut.
        assert_eq!(cut_at(b"abcdef"), 6);
        assert_eq!(cut_at(&"éé".as_bytes()[..3]), 2);
        // A line that ends after a character that is whole.
        assert_eq!(cut_at(&"é\né".as_bytes()[..4]), 3);
        // Where not even one character is whole, it is not none of it, or reading on would not go forward.
        assert_eq!(cut_at(&"é".as_bytes()[..1]), 1);
    }

    fn wrote(text: &str, total: usize) -> ExecOutput {
        ExecOutput {
            stdout: text.as_bytes().to_vec(),
            stdout_total: total,
            exit_code: Some(0),
            ..Default::default()
        }
    }

    #[test]
    fn what_fits_is_given_as_it_is() {
        assert_eq!(shown(&wrote("ab\ncd\n", 6), 0, 6), "ab\ncd\n");
        // The numbers are not those of what the command wrote, but of the text, which it left the
        // start of out; that makes no difference to a text that fits.
        assert_eq!(shown(&wrote("cd\n", 3), 3, 6), "cd\n");
    }

    #[test]
    fn what_does_not_fit_ends_at_a_line_and_says_where_to_read_on() {
        let note = |at: usize, of: usize| {
            format!(
                "[cut here: {at} of {of} bytes shown so far; to read on, call read_document again \
                 with the same arguments and from: {at}]"
            )
        };
        // Seven bytes were kept of eleven; the line that was cut is read again.
        assert_eq!(
            shown(&wrote("ab\ncd\ne", 11), 0, 7),
            format!("ab\ncd\n{}", note(6, 11))
        );
        // The numbers count from the start of the text, which the command left `from` bytes of out.
        assert_eq!(
            shown(&wrote("ab\ncd\ne", 11), 100, 7),
            format!("ab\ncd\n{}", note(106, 111))
        );
        // No line ends: the cut falls inside the line, and the note is on a line of its own.
        assert_eq!(
            shown(&wrote("abcdefg", 11), 0, 7),
            format!("abcdefg\n{}", note(7, 11))
        );
        // A character is never cut.
        assert_eq!(shown(&wrote("éé", 5), 0, 3), format!("é\n{}", note(2, 5)));
    }
}
