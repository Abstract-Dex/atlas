//! Local, inert previews. Index text by line and Word body text by paragraph.
use crate::files::{self, Cancel, Source};
use anyhow::{Context, Result, ensure};
use roxmltree::{Document, ParsingOptions};
use sha2::{Digest, Sha256};
use std::{
    io::{Cursor, Read},
    path::Path,
};

const ARCHIVE_LIMIT: u64 = 15 * 1024 * 1024;
const XML_LIMIT: u64 = 4 * 1024 * 1024;
const TEXT_LIMIT: usize = 65_536;
const WORD: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const STRICT: &str = "http://purl.oclc.org/ooxml/wordprocessingml/main";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Line,
    Paragraph,
}

impl Unit {
    pub fn for_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?;
        if ext.eq_ignore_ascii_case("txt") {
            Some(Self::Line)
        } else if ext.eq_ignore_ascii_case("docx") {
            Some(Self::Paragraph)
        } else {
            None
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Line => "line",
            Self::Paragraph => "paragraph",
        }
    }

    pub fn read(self, source: &Source, cancel: &Cancel) -> Result<Vec<String>> {
        let lines = match self {
            Self::Line => {
                let (found, text) = files::text(&source.root, &source.relative, cancel)?;
                ensure!(
                    found.version == source.version,
                    "File changed. Select it again."
                );
                text.lines().map(str::to_owned).collect()
            }
            Self::Paragraph => {
                cancel.check()?;
                let mut data = Vec::new();
                files::open(&source.root, &source.relative)?
                    .take(ARCHIVE_LIMIT + 1)
                    .read_to_end(&mut data)?;
                ensure!(data.len() as u64 <= ARCHIVE_LIMIT, "DOCX exceeds 15 MiB");
                ensure!(
                    <[u8; 32]>::from(Sha256::digest(&data)) == source.version,
                    "File changed. Select it again."
                );
                paragraphs(&data, cancel)?
            }
        };
        cancel.check()?;
        ensure!(
            lines.iter().any(|line| !line.trim().is_empty()),
            "No readable text"
        );
        Ok(lines)
    }

    pub fn preview(self, source: &Source, cited: Option<usize>, cancel: &Cancel) -> Result<String> {
        let lines = self.read(source, cancel)?;
        let mut text = String::new();
        if let Some(index) = cited {
            let line = lines.get(index).context("Citation unavailable")?;
            text.push_str(&format!("Cited {} {}\n{line}\n\n", self.name(), index + 1));
        }
        for (index, line) in lines.iter().enumerate() {
            text.push_str(&format!("[{}] {line}\n", index + 1));
        }
        Ok(text)
    }
}

fn decode_body(bytes: Vec<u8>) -> Result<String> {
    let decode = match bytes.as_slice() {
        [0xff, 0xfe, ..] => u16::from_le_bytes,
        [0xfe, 0xff, ..] => u16::from_be_bytes,
        _ => return Ok(String::from_utf8(bytes)?),
    };
    ensure!(bytes.len().is_multiple_of(2), "Truncated Word XML");
    let units = bytes[2..]
        .chunks_exact(2)
        .map(|pair| decode([pair[0], pair[1]]));
    Ok(char::decode_utf16(units).collect::<Result<String, _>>()?)
}

fn paragraphs(data: &[u8], cancel: &Cancel) -> Result<Vec<String>> {
    let mut archive = zip::ZipArchive::new(Cursor::new(data))?;
    let entry = archive.by_name("word/document.xml")?;
    ensure!(entry.size() <= XML_LIMIT, "DOCX body exceeds 4 MiB");
    let mut bytes = Vec::new();
    entry.take(XML_LIMIT + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= XML_LIMIT, "DOCX body exceeds 4 MiB");
    let xml = decode_body(bytes)?;
    let document = Document::parse_with_options(
        &xml,
        ParsingOptions {
            nodes_limit: 100_000,
            allow_dtd: false,
        },
    )?;
    let tag = document.root_element().tag_name();
    let word = tag.namespace().context("Missing Word namespace")?;
    ensure!(
        matches!(word, WORD | STRICT) && tag.name() == "document",
        "Unsupported Word document"
    );
    let body = document
        .root_element()
        .children()
        .find(|node| node.has_tag_name((word, "body")))
        .context("Missing Word body")?;
    let mut lines = Vec::new();
    let mut stack = vec![(body, None)];
    let mut size = 0;
    while let Some((node, mut current)) = stack.pop() {
        cancel.check()?;
        let tag = node.tag_name();
        if tag.namespace() != Some(word) {
            continue;
        }
        match tag.name() {
            "del" | "moveFrom" | "pPr" | "rPr" | "drawing" | "object" | "pict" => continue,
            "p" => {
                current = Some(lines.len());
                lines.push(String::new());
                size += 1;
            }
            "r" if node
                .children()
                .filter(|n| n.has_tag_name((word, "rPr")))
                .flat_map(|p| p.children())
                .any(|n| {
                    n.has_tag_name((word, "vanish"))
                        && !matches!(n.attribute((word, "val")), Some("0" | "false" | "off"))
                }) =>
            {
                continue;
            }
            element => {
                if let Some(index) = current {
                    let value = match element {
                        "t" => node.text().unwrap_or(""),
                        "tab" => "\t",
                        "noBreakHyphen" => "\u{2011}",
                        "softHyphen" => "\u{00ad}",
                        "br" | "cr" => "\n",
                        _ => "",
                    };
                    size += value.len();
                    lines[index].push_str(value);
                }
            }
        }
        ensure!(size <= TEXT_LIMIT, "Extracted Word text exceeds 64 KiB");
        stack.extend(
            node.children()
                .rev()
                .filter(|child| child.is_element())
                .map(|child| (child, current)),
        );
    }
    Ok(lines)
}

#[cfg(test)]
pub(crate) fn sample(namespace: &str, content: &str) -> Result<Vec<u8>> {
    use std::io::Write;
    let mut package = zip::ZipWriter::new(Cursor::new(Vec::new()));
    package.start_file(
        "word/document.xml",
        zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated),
    )?;
    write!(
        package,
        r#"<w:document xmlns:w="{namespace}"><w:body>{content}</w:body></w:document>"#
    )?;
    Ok(package.finish()?.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_body_requires_complete_units() -> Result<()> {
        let xml = "<t>₹800 𐐀</t>";
        for encode in [u16::to_le_bytes, u16::to_be_bytes] {
            let bytes = format!("\u{feff}{xml}")
                .encode_utf16()
                .flat_map(encode)
                .collect();
            assert_eq!(decode_body(bytes)?, xml);
        }
        assert!(decode_body(vec![0xff, 0xfe, 1]).is_err());
        Ok(())
    }

    #[test]
    fn word_body_preserves_positions_and_ignores_revisions_and_formatting() -> Result<()> {
        let cancel = Cancel::default();
        let xml = r#"<w:p/>
            <w:del><w:p><w:r><w:t>Deleted</w:t></w:r></w:p></w:del>
            <w:tbl><w:tr><w:tc><w:p>
            <w:pPr><w:tabs><w:tab/></w:tabs></w:pPr>
            <w:moveFrom><w:r><w:t>Moved</w:t></w:r></w:moveFrom>
            <w:r><w:rPr><w:vanish/></w:rPr><w:t>Hidden</w:t></w:r>
            <w:r><w:rPr><w:vanish w:val="false"/></w:rPr><w:t>Client</w:t><w:tab/><w:t>A</w:t><w:noBreakHyphen/><w:t>B</w:t><w:br/><w:t>₹800</w:t></w:r>
            </w:p></w:tc></w:tr></w:tbl>"#;
        for namespace in [WORD, STRICT] {
            assert_eq!(
                paragraphs(&sample(namespace, xml)?, &cancel)?,
                ["", "Client\tA\u{2011}B\n₹800"]
            );
        }
        assert!(paragraphs(&sample("unrelated", xml)?, &cancel).is_err());
        let oversized = format!(
            "<w:p><w:r><w:t>{}</w:t></w:r></w:p>",
            "a".repeat(TEXT_LIMIT + 1)
        );
        assert!(paragraphs(&sample(WORD, &oversized)?, &cancel).is_err());
        cancel.stop();
        assert!(paragraphs(&sample(WORD, xml)?, &cancel).is_err());
        Ok(())
    }
}
