//! Ticket 03: workspaces, each with its own encrypted OpenRouter key.

use crate::support::{TestApp, VALID_KEY, browser, location, signed_in};

#[tokio::test]
async fn new_workspace_refuses_an_invalid_key_and_encrypts_a_valid_one() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    assert_eq!(location(&client.get(&t.url).send().await.unwrap()), "/workspaces/new");

    let invalid = [("name", "Research"), ("openrouter_key", "sk-or-v1-revoked")];
    let response = client.post(format!("{}/workspaces", t.url)).form(&invalid).send().await.unwrap();
    assert_eq!(response.status(), 422);
    assert!(response.text().await.unwrap().contains("OpenRouter rejected this key"));

    let valid = [("name", "Research"), ("openrouter_key", VALID_KEY), ("models", "acme/small-tools")];
    let response = client.post(format!("{}/workspaces", t.url)).form(&valid).send().await.unwrap();
    assert_eq!(location(&response), "/");
    assert!(client.get(&t.url).send().await.unwrap().text().await.unwrap().contains("Research"));

    let stored: Vec<u8> = sqlx::query_scalar("SELECT openrouter_key FROM workspaces").fetch_one(&t.app.db).await.unwrap();
    assert!(!String::from_utf8_lossy(&stored).contains("valid"), "the key must be stored encrypted");
    t.cleanup().await;
}

#[tokio::test]
async fn each_workspace_sees_only_its_own_settings() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    let research = t.create_workspace(&client, "Research", &format!("{VALID_KEY}-1111")).await;
    let legal = t.create_workspace(&client, "Legal", &format!("{VALID_KEY}-2222")).await;

    let page = |client: reqwest::Client, url: String| async move { client.get(url).send().await.unwrap().text().await.unwrap() };
    let settings = page(client.clone(), format!("{}/settings", t.url)).await;
    assert!(settings.contains("…2222") && !settings.contains("…1111"), "the newest workspace is current");

    let switch = client.post(format!("{}/workspaces/switch", t.url)).form(&[("id", research.as_str())]).send().await.unwrap();
    assert_eq!(location(&switch), "/");
    let settings = page(client.clone(), format!("{}/settings", t.url)).await;
    assert!(settings.contains("…1111") && !settings.contains("…2222"));

    let replace = [("openrouter_key", format!("{VALID_KEY}-3333"))];
    client.post(format!("{}/settings/openrouter-key", t.url)).form(&replace).send().await.unwrap();
    assert!(page(client.clone(), format!("{}/settings", t.url)).await.contains("…3333"));
    client.post(format!("{}/workspaces/switch", t.url)).form(&[("id", legal.as_str())]).send().await.unwrap();
    let settings = page(client.clone(), format!("{}/settings", t.url)).await;
    assert!(settings.contains("…2222") && !settings.contains("…3333"), "replacing a key touches only the current workspace");

    let unknown = uuid::Uuid::new_v4().to_string();
    let response = browser().post(format!("{}/workspaces/switch", t.url)).form(&[("id", unknown.as_str())]).send().await.unwrap();
    assert_eq!(location(&response), "/signin");
    t.cleanup().await;
}
