//! Ticket 05: a chat question gets a streamed, labelled answer.

use crate::support::{TestApp, VALID_KEY, location, signed_in};

#[tokio::test]
async fn a_question_streams_an_answer_with_its_label() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    t.create_workspace(&client, "Research", VALID_KEY).await;
    // The knowledge agent runs first and finds nothing; the writer answers.
    t.openrouter.reply([
        crate::stub::Reply::Text("Nothing to search for.".into()),
        crate::stub::Reply::Text("Atlas answers questions about documents.".into()),
    ]);

    let response = client.post(format!("{}/chat", t.url)).form(&[("question", "What is Atlas?")]).send().await.unwrap();
    let conversation = location(&response).to_string();
    let page = client.get(format!("{}{conversation}", t.url)).send().await.unwrap().text().await.unwrap();
    let stream = page.split("data-stream=\"").nth(1).unwrap().split('"').next().unwrap().to_string();

    let events = client.get(format!("{}{stream}", t.url)).send().await.unwrap().text().await.unwrap();
    let tokens: String = events
        .lines()
        .collect::<Vec<_>>()
        .windows(2)
        .filter(|w| w[0] == "event: token")
        .map(|w| w[1].trim_start_matches("data: ").to_string())
        .collect();
    assert_eq!(tokens, "Atlas answers questions about documents.");
    let done = events.split("event: done").nth(1).expect("a done event");
    assert!(done.contains("acme/medium-vision"), "the label names the model");
    assert!(done.contains("Jev: chat (p=0.91), difficulty 0.50"), "the label gives Jev's routing reason");
    assert!(done.contains("32 tokens") && done.contains("$0.00084"), "the label gives the turn's tokens and cost");

    let page = client.get(format!("{}{conversation}", t.url)).send().await.unwrap().text().await.unwrap();
    assert!(page.contains("Atlas answers questions about documents.") && page.contains("32 tokens"), "a reload shows the stored reply");
    t.cleanup().await;
}
