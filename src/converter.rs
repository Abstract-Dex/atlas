//! The Converter: turns a PDF into Atlas's own model of a document.
//!
//! It wraps docling.rs and reads its document JSON (docling's stable wire
//! format) into pages, text items and figures, each anchored to regions. It
//! then cuts the text into passages with docling's HybridChunker, counting
//! tokens with the embedding model's tokenizer (ADR 0005), and resolves
//! every passage back to the regions of the items it was built from. Nothing
//! outside this module sees a docling type.

use std::{collections::HashMap, path::Path};

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use docling::{DocumentConverter, InputFormat, SourceDocument};
use docling_core::{
    DoclingDocument,
    chunker::{HuggingFaceTokenizer, HybridChunker},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The embedding model's input window; passages are cut to fit it.
const WINDOW_TOKENS: usize = 512;

/// A box on one page, as fractions of the page measured from its top-left corner.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Region {
    pub page: i32,
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

impl Region {
    /// The box's width, as a fraction of the page.
    pub fn width(&self) -> f64 {
        self.right - self.left
    }

    /// The box's height, as a fraction of the page.
    pub fn height(&self) -> f64 {
        self.bottom - self.top
    }
}

/// One page and its size in points.
#[derive(Clone, Debug)]
pub struct Page {
    pub number: i32,
    pub width: f64,
    pub height: f64,
}

/// A run of text docling found: a heading, paragraph, caption or list item.
#[derive(Clone, Debug)]
pub struct TextItem {
    pub label: String,
    pub text: String,
    pub regions: Vec<Region>,
}

/// An image region of a page, with docling's caption and a PNG crop when it has them.
#[derive(Clone, Debug)]
pub struct FigureItem {
    pub region: Region,
    pub caption: Option<String>,
    pub png: Option<Vec<u8>>,
}

/// A passage before it is stored: its text, the headings above it and its regions.
#[derive(Clone, Debug)]
pub struct PassageDraft {
    pub text: String,
    pub headings: Vec<String>,
    pub regions: Vec<Region>,
}

/// A converted document.
pub struct Converted {
    pub pages: Vec<Page>,
    pub texts: Vec<TextItem>,
    pub figures: Vec<FigureItem>,
    document: DoclingDocument,
    /// Regions of every item, by its ref in docling's JSON (`#/texts/3`).
    regions: HashMap<String, Vec<Region>>,
}

/// Converts PDFs and cuts them into passages; build one per worker process.
pub struct Converter {
    docling: DocumentConverter,
    chunker: HybridChunker<HuggingFaceTokenizer>,
}

impl Converter {
    /// Loads the chunker's tokenizer from `models_dir`; docling finds its own models there too.
    pub fn new(models_dir: &Path) -> Result<Self> {
        let path = models_dir.join("e5/tokenizer.json");
        let probe = HuggingFaceTokenizer::from_file(&path, WINDOW_TOKENS)
            .map_err(|e| anyhow!(e))
            .with_context(|| format!("loading {}; run scripts/fetch-models.sh", path.display()))?;
        let budget = WINDOW_TOKENS - probe.num_special_tokens();
        let tokenizer = HuggingFaceTokenizer::from_file(&path, budget).map_err(|e| anyhow!(e))?;
        Ok(Self { docling: DocumentConverter::new(), chunker: HybridChunker::new(tokenizer) })
    }

    /// Converts a PDF. Blocking and CPU-heavy: call it from a blocking thread.
    pub fn convert(&self, pdf: &[u8]) -> Result<Converted> {
        let source = SourceDocument::from_bytes("document.pdf", InputFormat::Pdf, pdf.to_vec());
        let result = self.docling.convert(source).map_err(|e| anyhow!("{e}"))?;
        let json: Value = serde_json::from_str(&result.document.export_to_json())?;
        read(json, result.document)
    }

    /// Cuts a converted document into passages anchored to regions.
    pub fn passages(&self, converted: &Converted) -> Vec<PassageDraft> {
        self.chunker
            .chunk(&converted.document)
            .into_iter()
            .filter(|chunk| !chunk.text.trim().is_empty())
            .map(|chunk| {
                let mut regions: Vec<Region> = Vec::new();
                for item in &chunk.doc_items {
                    for region in converted.regions.get(&item.self_ref).into_iter().flatten() {
                        if !regions.contains(region) {
                            regions.push(region.clone());
                        }
                    }
                }
                PassageDraft { text: chunk.text, headings: chunk.headings.unwrap_or_default(), regions }
            })
            .collect()
    }
}

/// Reads docling's document JSON into Atlas's model.
fn read(json: Value, document: DoclingDocument) -> Result<Converted> {
    let mut pages: Vec<Page> = json["pages"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(_, page)| Page {
            number: page["page_no"].as_i64().unwrap_or(0) as i32,
            width: page["size"]["width"].as_f64().unwrap_or(0.0),
            height: page["size"]["height"].as_f64().unwrap_or(0.0),
        })
        .collect();
    pages.sort_by_key(|p| p.number);
    if pages.is_empty() {
        bail!("the PDF has no pages");
    }
    let sizes: HashMap<i32, (f64, f64)> = pages.iter().map(|p| (p.number, (p.width, p.height))).collect();

    let mut regions = HashMap::new();
    for kind in ["texts", "tables", "pictures"] {
        for item in json[kind].as_array().into_iter().flatten() {
            let anchored: Vec<Region> = item["prov"].as_array().into_iter().flatten().filter_map(|p| region(p, &sizes)).collect();
            regions.insert(item["self_ref"].as_str().unwrap_or_default().to_string(), anchored);
        }
    }
    let text_of = |reference: &Value| {
        let index = reference["$ref"].as_str()?.strip_prefix("#/texts/")?.parse::<usize>().ok()?;
        json["texts"][index]["text"].as_str().map(str::to_owned)
    };

    let texts = json["texts"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|item| TextItem {
            label: item["label"].as_str().unwrap_or_default().into(),
            text: item["text"].as_str().unwrap_or_default().into(),
            regions: regions[item["self_ref"].as_str().unwrap_or_default()].clone(),
        })
        .collect();
    let figures = json["pictures"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let region = regions[item["self_ref"].as_str()?].first()?.clone();
            let caption = item["captions"].as_array().and_then(|c| c.first()).and_then(text_of);
            let png = item["image"]["uri"]
                .as_str()
                .and_then(|uri| uri.strip_prefix("data:image/png;base64,"))
                .and_then(|data| base64::engine::general_purpose::STANDARD.decode(data).ok());
            Some(FigureItem { region, caption, png })
        })
        .collect();
    Ok(Converted { pages, texts, figures, document, regions })
}

/// One provenance entry as a region; docling may measure from either corner.
fn region(prov: &Value, sizes: &HashMap<i32, (f64, f64)>) -> Option<Region> {
    let page = prov["page_no"].as_i64()? as i32;
    let (width, height) = *sizes.get(&page)?;
    let b = &prov["bbox"];
    let (l, t, r, bottom) = (b["l"].as_f64()?, b["t"].as_f64()?, b["r"].as_f64()?, b["b"].as_f64()?);
    let (top, bottom) = match b["coord_origin"].as_str() {
        Some("BOTTOMLEFT") => (height - t, height - bottom),
        _ => (t, bottom),
    };
    Some(Region { page, left: l / width, top: top / height, right: r / width, bottom: bottom / height })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn regions_are_measured_from_the_top_left_whichever_corner_docling_used() {
        let sizes = HashMap::from([(1, (600.0, 800.0))]);
        let top_left = json!({"page_no": 1, "bbox": {"l": 60.0, "t": 80.0, "r": 300.0, "b": 160.0, "coord_origin": "TOPLEFT"}});
        let bottom_left = json!({"page_no": 1, "bbox": {"l": 60.0, "t": 720.0, "r": 300.0, "b": 640.0, "coord_origin": "BOTTOMLEFT"}});
        let expected = Region { page: 1, left: 0.1, top: 0.1, right: 0.5, bottom: 0.2 };
        assert_eq!(region(&top_left, &sizes), Some(expected.clone()));
        assert_eq!(region(&bottom_left, &sizes), Some(expected));
    }
}
