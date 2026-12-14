//! Ticket 09: the Converter seam, on a two-page fixture PDF with one figure.

use atlas::converter::Converter;

fn converted() -> (Converter, atlas::converter::Converted) {
    let converter = Converter::new(".models".as_ref()).expect("models are fetched by scripts/fetch-models.sh");
    let pdf = std::fs::read("tests/fixtures/sample.pdf").unwrap();
    let converted = converter.convert(&pdf).expect("the fixture converts");
    (converter, converted)
}

#[test]
fn converts_pages_text_regions_and_figures() {
    let (_, doc) = converted();
    assert_eq!(doc.pages.len(), 2);
    assert_eq!((doc.pages[0].width, doc.pages[0].height), (612.0, 792.0));

    let title = doc.texts.iter().find(|t| t.text == "Quarterly Field Report").expect("the title is a text item");
    assert_eq!(title.regions.len(), 1);
    let region = &title.regions[0];
    assert_eq!(region.page, 1);
    assert!(region.top < 0.1 && region.bottom < 0.15 && region.left < 0.15, "top-left origin, as page fractions: {region:?}");

    assert_eq!(doc.figures.len(), 1);
    let figure = &doc.figures[0];
    assert_eq!(figure.region.page, 1);
    assert!(figure.region.top > 0.25 && figure.region.bottom < 0.55, "{:?}", figure.region);
    assert_eq!(figure.caption.as_deref(), Some("Figure 1: Soil samples collected per site."));
    assert!(figure.png.as_ref().is_some_and(|png| png.starts_with(b"\x89PNG")), "the figure is cropped");
}

#[test]
fn passages_carry_their_regions_across_a_page_break() {
    let (converter, doc) = converted();
    let passages = converter.passages(&doc);
    assert!(!passages.is_empty());
    assert!(passages.iter().all(|p| !p.regions.is_empty()), "every passage is anchored");

    let crossing = passages.iter().find(|p| p.text.contains("eastern plots")).expect("the page-break paragraph");
    let pages: Vec<i32> = crossing.regions.iter().map(|r| r.page).collect();
    assert!(pages.contains(&1) && pages.contains(&2), "a region on each page: {pages:?}");
    let conclusions = passages.iter().find(|p| p.text.contains("visited again in spring")).unwrap();
    assert_eq!(conclusions.headings, ["Conclusions"]);
}
