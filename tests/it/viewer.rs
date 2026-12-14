//! Ticket 12: the PDF viewer, through the HTTP API.

use reqwest::multipart::{Form, Part};

use crate::support::{TestApp, VALID_KEY, signed_in, wait_for_stage};

#[tokio::test]
async fn a_search_hit_opens_the_viewer_with_its_regions_on_every_page_in_this_workspace_only() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    t.create_workspace(&client, "Research", VALID_KEY).await;
    let pdf = std::fs::read("tests/fixtures/sample.pdf").unwrap();
    let form = Form::new().part("file", Part::bytes(pdf).file_name("field-report.pdf"));
    client.post(format!("{}/documents", t.url)).multipart(form).send().await.unwrap();
    t.start_worker(1);
    assert_eq!(wait_for_stage(&t, "indexed").await, "indexed");

    let results = client.get(format!("{}/knowledge/results?q=eastern+plots+moisture", t.url)).send().await.unwrap().text().await.unwrap();
    let link = results.split("href=\"").find(|s| s.contains("/view?passage=")).unwrap().split('"').next().unwrap().to_string();
    let viewer = client.get(format!("{}{link}", t.url)).send().await.unwrap().text().await.unwrap();
    assert!(viewer.contains("data-start=\"1\""), "opens at the passage's first page");
    for page in ["page-1", "page-2"] {
        let section = viewer.split(&format!("id=\"{page}\"")).nth(1).unwrap().split("class=\"page ").next().unwrap();
        assert!(section.contains("class=\"highlight"), "highlighted on {page}");
    }
    let original = format!("{}{}", t.url, link.replace("/view", "/original").split('?').next().unwrap());
    assert!(client.get(&original).send().await.unwrap().bytes().await.unwrap().starts_with(b"%PDF"));

    t.create_workspace(&client, "Other", VALID_KEY).await;
    assert_eq!(client.get(format!("{}{link}", t.url)).send().await.unwrap().status(), 404, "another workspace cannot open it");
    assert_eq!(client.get(&original).send().await.unwrap().status(), 404, "nor fetch its original");
    t.cleanup().await;
}
