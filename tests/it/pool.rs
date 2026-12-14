//! Ticket 04: the catalog, the workspace's pool, and tiers.

use serde_json::json;

use crate::support::{TestApp, VALID_KEY, location, signed_in};

async fn text(client: &reqwest::Client, url: String) -> String {
    client.get(url).send().await.unwrap().text().await.unwrap()
}

#[tokio::test]
async fn catalog_shows_badges_hides_routers_and_refreshes() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    let page = text(&client, format!("{}/workspaces/new", t.url)).await;
    assert!(page.contains("Acme: Medium Vision"));
    assert!(page.contains("$1.00 / $4.00 per M"), "price per million tokens");
    assert!(page.contains("200K"), "context length");
    assert!(page.contains(">tools<") && page.contains(">vision<"));
    assert!(!page.contains("openrouter/auto") && !page.contains("typesafe/jev"));

    t.openrouter.add_model(json!({
        "id": "acme/brand-new", "name": "Acme: Brand New", "context_length": 8000,
        "pricing": {"prompt": "0.000002", "completion": "0.000002"},
        "architecture": {"input_modalities": ["text"]}, "supported_parameters": ["tools"]
    }));
    assert!(!text(&client, format!("{}/workspaces/new", t.url)).await.contains("Acme: Brand New"));
    let refresh = client.post(format!("{}/catalog/refresh", t.url)).form(&[("back", "/workspaces/new")]).send().await.unwrap();
    assert_eq!(location(&refresh), "/workspaces/new");
    assert!(text(&client, format!("{}/workspaces/new", t.url)).await.contains("Acme: Brand New"));
    t.cleanup().await;
}

#[tokio::test]
async fn pool_needs_a_tool_model_and_warns_without_vision() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    let no_tools = [("name", "Research"), ("openrouter_key", VALID_KEY), ("models", "acme/cheap-chat")];
    let response = client.post(format!("{}/workspaces", t.url)).form(&no_tools).send().await.unwrap();
    assert_eq!(response.status(), 422);
    assert!(response.text().await.unwrap().contains("at least one model that can call tools"));

    let text_only = [("name", "Research"), ("openrouter_key", VALID_KEY), ("models", "acme/small-tools")];
    let response = client.post(format!("{}/workspaces", t.url)).form(&text_only).send().await.unwrap();
    assert_eq!(location(&response), "/");
    assert!(text(&client, format!("{}/settings", t.url)).await.contains("figures won't be captioned"));

    let with_vision = [("models", "acme/small-tools"), ("models", "acme/medium-vision")];
    let response = client.post(format!("{}/settings/pool", t.url)).form(&with_vision).send().await.unwrap();
    assert_eq!(location(&response), "/settings");
    assert!(!text(&client, format!("{}/settings", t.url)).await.contains("figures won't be captioned"));

    let response = client.post(format!("{}/settings/pool", t.url)).form(&[("models", "acme/cheap-chat")]).send().await.unwrap();
    assert_eq!(response.status(), 422, "saving a pool without tools is refused in Settings too");
    t.cleanup().await;
}

#[tokio::test]
async fn pins_override_tiers_and_missing_or_expired_models_are_unavailable() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    t.create_workspace(&client, "Research", VALID_KEY).await;
    let settings = text(&client, format!("{}/settings", t.url)).await;
    assert!(settings.contains(r#"data-tier="acme/large-tools:large""#));

    let pin = [("model", "acme/large-tools"), ("tier", "small")];
    client.post(format!("{}/settings/pool/pin", t.url)).form(&pin).send().await.unwrap();
    let settings = text(&client, format!("{}/settings", t.url)).await;
    assert!(settings.contains(r#"data-tier="acme/large-tools:small""#));

    t.openrouter.remove_model("acme/small-tools");
    t.openrouter.expire_model("acme/medium-vision", "2020-01-01");
    client.post(format!("{}/catalog/refresh", t.url)).form(&[("back", "/settings")]).send().await.unwrap();
    let settings = text(&client, format!("{}/settings", t.url)).await;
    assert!(settings.contains(r#"data-tier="acme/small-tools:unavailable""#));
    assert!(settings.contains(r#"data-tier="acme/medium-vision:unavailable""#));
    assert!(settings.contains("no longer offered by OpenRouter"));
    t.cleanup().await;
}
