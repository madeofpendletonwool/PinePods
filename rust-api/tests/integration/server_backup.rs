//! Server backup and restore on SQLite (PostgreSQL and MariaDB use pg_dump / mysqldump).

use crate::harness::*;

async fn fullname(app: &TestApp, id: i32) -> Option<String> {
    text(app, &format!(r#"SELECT fullname FROM "Users" WHERE userid = {id}"#)).await
}

#[tokio::test]
async fn sqlite_backup_restores_the_data() {
    let app = TestApp::new().await;
    if app.backend() != Backend::Sqlite {
        return;
    }
    let admin = app.admin().await;
    let kept = app.user("kept").await;
    let name = "Before; it''s -- not a comment";
    exec(&app, &format!(r#"UPDATE "Users" SET fullname = '{name}' WHERE userid = {}"#, kept.id)).await;

    let url = app.feed("backup.xml", &Feed::with_episodes("Backup Show", 1));
    let pod = app.subscribe(&kept, &url, 1).await;
    let ep = app.episode_id(&kept, pod, "Episode 1").await;
    let note = app.post("/api/data/notes").key(&kept).json(&json!({ "episode_id": ep, "start": 3, "text": "in the backup" })).send().await.ok_json();

    let res = app.post("/api/data/backup_server").key(admin).json(&json!({ "database_pass": "" })).send().await;
    res.assert_ok();
    let dump = res.text();
    assert!(dump.starts_with("-- Pinepods SQLite backup\n"), "{}", &dump[..dump.len().min(200)]);
    let path = std::env::temp_dir().join(format!("pinepods-test-backup-{}-{}.sql", std::process::id(), kept.id));
    std::fs::write(&path, &dump).unwrap();

    exec(&app, &format!(r#"UPDATE "Users" SET fullname = 'After' WHERE userid = {}"#, kept.id)).await;
    let extra = app.user("extra").await;
    exec(&app, r#"DELETE FROM "ListeningNotes""#).await;

    app.db().restore_server_data_from_path(&path).await.unwrap();
    assert_eq!(fullname(&app, kept.id).await.as_deref(), Some("Before; it's -- not a comment"));
    assert_eq!(fullname(&app, extra.id).await, None);
    let notes = app.get("/api/data/notes").key(&kept).send().await.ok_json();
    assert_eq!(notes["notes"][0], note);
    // The restored admin key still works, and new rows still get ids.
    app.user("later").await;

    // Text with a NUL in it survives, also from a backup that holds it as is.
    exec(&app, &format!(r#"UPDATE "Users" SET fullname = 'a' || char(0) || 'b' WHERE userid = {}"#, kept.id)).await;
    let res = app.post("/api/data/backup_server").key(admin).json(&json!({ "database_pass": "" })).send().await;
    let with_nul = res.text();
    let raw = with_nul.replace("CAST(X'610062' AS TEXT)", "'a\0b'");
    assert_ne!(raw, with_nul);
    for text in [&with_nul, &raw] {
        std::fs::write(&path, text).unwrap();
        exec(&app, &format!(r#"UPDATE "Users" SET fullname = 'After' WHERE userid = {}"#, kept.id)).await;
        app.db().restore_server_data_from_path(&path).await.unwrap();
        assert_eq!(fullname(&app, kept.id).await.as_deref(), Some("a\0b"));
    }

    // A backup from a newer version is refused and changes nothing.
    std::fs::write(
        &path,
        format!("{dump}INSERT INTO schema_migrations (version, name, checksum) VALUES ('999', 'future', 'x');\n"),
    )
    .unwrap();
    exec(&app, &format!(r#"UPDATE "Users" SET fullname = 'Unchanged' WHERE userid = {}"#, kept.id)).await;
    let err = app.db().restore_server_data_from_path(&path).await.unwrap_err();
    assert!(format!("{err:?}").contains("newer"), "{err:?}");
    assert_eq!(fullname(&app, kept.id).await.as_deref(), Some("Unchanged"));

    // So is a PostgreSQL dump.
    std::fs::write(&path, "--\n-- PostgreSQL database dump\n--\n\"EpisodeIDAliases\"\n").unwrap();
    let err = app.db().restore_server_data_from_path(&path).await.unwrap_err();
    assert!(format!("{err:?}").contains("PostgreSQL or MySQL"), "{err:?}");

    let _ = std::fs::remove_file(&path);
}
