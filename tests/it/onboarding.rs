//! Ticket 02: onboarding creates the one user, then the console needs a sign-in.

use crate::support::{TestApp, browser, location};

const NAME: &str = "ada";
const PASSWORD: &str = "correct horse battery";

#[tokio::test]
async fn fresh_install_sends_every_console_page_to_onboarding() {
    let t = TestApp::spawn().await;
    let response = browser().get(&t.url).send().await.unwrap();
    assert_eq!(location(&response), "/onboarding");
    let response = browser().get(format!("{}/signin", t.url)).send().await.unwrap();
    assert_eq!(location(&response), "/onboarding");
    t.cleanup().await;
}

#[tokio::test]
async fn onboarding_creates_the_only_user_once() {
    let t = TestApp::spawn().await;
    let client = browser();
    let form = [("name", NAME), ("password", PASSWORD)];
    let response = client.post(format!("{}/onboarding", t.url)).form(&form).send().await.unwrap();
    assert_eq!(location(&response), "/");
    assert_eq!(location(&client.get(&t.url).send().await.unwrap()), "/workspaces/new", "signed in");

    let stranger = browser();
    let response = stranger.get(format!("{}/onboarding", t.url)).send().await.unwrap();
    assert_eq!(location(&response), "/signin");
    let second = [("name", "eve"), ("password", "another password")];
    let response = stranger.post(format!("{}/onboarding", t.url)).form(&second).send().await.unwrap();
    assert_eq!(location(&response), "/signin");
    let response = stranger.post(format!("{}/signin", t.url)).form(&second).send().await.unwrap();
    assert_eq!(response.status(), 401, "the second user must not exist");
    t.cleanup().await;
}

#[tokio::test]
async fn sign_in_refuses_a_wrong_password_and_sign_out_ends_the_session() {
    let t = TestApp::spawn().await;
    browser().post(format!("{}/onboarding", t.url)).form(&[("name", NAME), ("password", PASSWORD)]).send().await.unwrap();

    let client = browser();
    assert_eq!(location(&client.get(&t.url).send().await.unwrap()), "/signin");
    let wrong = [("name", NAME), ("password", "wrong password")];
    let response = client.post(format!("{}/signin", t.url)).form(&wrong).send().await.unwrap();
    assert_eq!(response.status(), 401);
    assert!(response.text().await.unwrap().contains("Wrong name or password"));

    let right = [("name", NAME), ("password", PASSWORD)];
    let response = client.post(format!("{}/signin", t.url)).form(&right).send().await.unwrap();
    assert_eq!(location(&response), "/");
    assert_eq!(location(&client.get(&t.url).send().await.unwrap()), "/workspaces/new", "signed in");

    let response = client.post(format!("{}/signout", t.url)).send().await.unwrap();
    assert_eq!(location(&response), "/signin");
    assert_eq!(location(&client.get(&t.url).send().await.unwrap()), "/signin");
    t.cleanup().await;
}

#[tokio::test]
async fn reset_password_sets_a_new_one_and_signs_out_every_session() {
    let t = TestApp::spawn().await;
    let client = crate::support::signed_in(&t).await;
    assert_eq!(location(&client.get(&t.url).send().await.unwrap()), "/workspaces/new", "signed in");

    let (user, password) = atlas::users::reset_password(&t.app.db).await.unwrap().expect("the user exists");
    assert_eq!(user.name, "ada", "it names the user, in case that was forgotten too");
    assert!(password.len() >= 20, "a strong password: {password}");
    assert_eq!(location(&client.get(&t.url).send().await.unwrap()), "/signin", "every session is signed out");

    let old = [("name", "ada"), ("password", "correct horse battery")];
    let response = browser().post(format!("{}/signin", t.url)).form(&old).send().await.unwrap();
    assert_eq!(response.status(), 401, "the old password is refused");
    let new = [("name", "ada"), ("password", password.as_str())];
    let response = browser().post(format!("{}/signin", t.url)).form(&new).send().await.unwrap();
    assert_eq!(location(&response), "/", "the new one signs in");
    t.cleanup().await;
}
