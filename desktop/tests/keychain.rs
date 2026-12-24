use gpui::Application;

#[test]
#[ignore = "requires a graphical session with an unlocked Secret Service collection"]
fn system_keychain_round_trip() {
    let (tx, rx) = std::sync::mpsc::channel();
    Application::new().run(move |cx| {
        let reference = format!("atlas://test/{}", uuid::Uuid::new_v4());
        let write = cx.write_credentials(&reference, "Test", b"atlas-fixture");
        cx.spawn(async move |cx| {
            let result = async {
                write.await?;
                let saved = cx.update(|cx| cx.read_credentials(&reference))?.await;
                cx.update(|cx| cx.delete_credentials(&reference))?.await?;
                anyhow::ensure!(saved?.is_some_and(
                    |(provider, value)| provider == "Test" && value == b"atlas-fixture"
                ));
                anyhow::ensure!(
                    cx.update(|cx| cx.read_credentials(&reference))?
                        .await?
                        .is_none()
                );
                anyhow::Ok(())
            }
            .await;
            tx.send(result).unwrap();
            let _ = cx.update(|cx| cx.quit());
        })
        .detach();
    });
    rx.recv().unwrap().unwrap();
}
