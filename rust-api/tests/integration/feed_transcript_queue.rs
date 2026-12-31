//! The feed transcript to-do list: new or changed links make an episode due, and a fetch clears that.

use pinepods_api::services::feed_transcripts;

use crate::harness::sql;
use crate::harness::*;

const VTT_A: &str = "WEBVTT\n\n00:00:01.000 --> 00:00:03.000\nFirst transcript words.\n";
const VTT_B: &str = "WEBVTT\n\n00:00:01.000 --> 00:00:03.000\nSecond transcript words.\n";

fn transcript_tag(url: &str, mime: &str) -> String {
    format!("      <podcast:transcript url=\"{}\" type=\"{mime}\"/>\n", crate::harness::rss::esc(url))
}

fn hits(app: &TestApp, path: &str) -> usize {
    app.fixtures().hits(path).len()
}

async fn transcript_text(app: &TestApp, episode_id: i32) -> Option<String> {
    sql::text(
        app,
        &format!(r#"SELECT TranscriptText FROM "EpisodeTranscripts" WHERE EpisodeID = {episode_id} AND Source = 'feed' AND Status = 'complete'"#),
    )
    .await
}

async fn set_links(app: &TestApp, episode_id: i32, link: &str) {
    use pinepods_api::database::DatabasePool;
    let json = serde_json::json!([{ "url": link, "mime_type": "text/vtt" }]).to_string();
    match app.db() {
        DatabasePool::Postgres(pool) => {
            sqlx::query(r#"UPDATE "Episodes" SET transcriptsjson = $1 WHERE episodeid = $2"#)
                .bind(&json).bind(episode_id).execute(pool).await.unwrap();
        }
        DatabasePool::Sqlite(pool) => {
            sqlx::query(r#"UPDATE "Episodes" SET transcriptsjson = $1 WHERE episodeid = $2"#)
                .bind(&json).bind(episode_id).execute(pool).await.unwrap();
        }
        DatabasePool::MySQL(pool) => {
            sqlx::query("UPDATE Episodes SET TranscriptsJSON = ? WHERE EpisodeID = ?")
                .bind(&json).bind(episode_id).execute(pool).await.unwrap();
        }
    }
}

async fn mark_count(app: &TestApp, episode_id: i32, where_: &str) -> Option<i64> {
    sql::int(
        app,
        &format!(r#"SELECT COUNT(*) FROM "Episodes" WHERE EpisodeID = {episode_id} AND {where_}"#),
    )
    .await
}

/// A feed whose only episode publishes `url` as a VTT transcript.
fn feed(url: &str) -> Feed {
    Feed::new("Queue Show").episode(Episode::new(1).extra(&transcript_tag(url, "text/vtt")))
}

#[tokio::test(flavor = "multi_thread")]
async fn new_links_are_fetched_and_the_mark_is_cleared() {
    let app = TestApp::new().await;
    let user = app.user("listener").await;
    let url = app.fixtures().serve("t/a.vtt", Fixture::new("text/vtt", VTT_A));
    let plain = Feed::new("Queue Show").episode(Episode::new(1)).to_xml();
    app.fixtures().serve_feed("show.xml", plain);
    let pod = app.subscribe(&user, &app.fixtures().url("show.xml"), 1).await;
    let ep = app.episode_id(&user, pod, "Episode 1").await;

    // Nothing has links yet, so there is nothing to fetch.
    feed_transcripts::run_due(app.db()).await.unwrap();
    assert_eq!(hits(&app, "t/a.vtt"), 0);

    app.fixtures().serve_feed(
        "show.xml",
        Feed::new("Queue Show").episode(Episode::new(1).extra(&transcript_tag(&url, "text/vtt"))).to_xml(),
    );
    app.refresh().await;
    assert_eq!(mark_count(&app, ep, "TranscriptDue IS NOT NULL").await, Some(1), "new links are due");
    feed_transcripts::run_due(app.db()).await.unwrap();
    assert_eq!(hits(&app, "t/a.vtt"), 1);
    assert_eq!(mark_count(&app, ep, "TranscriptDue IS NULL").await, Some(1));
    assert_eq!(transcript_text(&app, ep).await.as_deref(), Some("First transcript words."));

    // Nothing due: the next run makes no request.
    feed_transcripts::run_due(app.db()).await.unwrap();
    assert_eq!(hits(&app, "t/a.vtt"), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_fetch_waits_seven_days() {
    let app = TestApp::new().await;
    let user = app.user("listener").await;
    let missing = app.fixtures().url("t/missing.vtt");
    let url = app.fixtures().serve_feed("broken.xml", feed(&missing).to_xml());
    let pod = app.subscribe(&user, &url, 1).await;
    let ep = app.episode_id(&user, pod, "Episode 1").await;

    feed_transcripts::run_due(app.db()).await.unwrap();
    assert_eq!(hits(&app, "t/missing.vtt"), 1);
    assert_eq!(
        sql::int(&app, r#"SELECT COUNT(*) FROM "EpisodeTranscripts" WHERE Source = 'feed' AND Status = 'failed'"#).await,
        Some(1)
    );
    assert_eq!(mark_count(&app, ep, "TranscriptDue IS NOT NULL AND TranscriptDue > NOW()").await, Some(1));
    assert_eq!(mark_count(&app, ep, "TranscriptDue IS NULL").await, Some(0));

    feed_transcripts::run_due(app.db()).await.unwrap();
    assert_eq!(hits(&app, "t/missing.vtt"), 1, "a failed fetch waits before it's tried again");

    // Once the retry is due it tries again.
    sql::exec(&app, &format!(r#"UPDATE "Episodes" SET TranscriptDue = '2000-01-01 00:00:00' WHERE EpisodeID = {ep}"#)).await;
    feed_transcripts::run_due(app.db()).await.unwrap();
    assert_eq!(hits(&app, "t/missing.vtt"), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_changed_link_is_refetched_and_a_changed_retry_keeps_the_old_text() {
    let app = TestApp::new().await;
    let user = app.user("listener").await;
    let a = app.fixtures().serve("t/a.vtt", Fixture::new("text/vtt", VTT_A));
    let b = app.fixtures().serve("t/b.vtt", Fixture::new("text/vtt", VTT_B));
    let url = app.fixtures().serve_feed("changed.xml", feed(&a).to_xml());
    let pod = app.subscribe(&user, &url, 1).await;
    let ep = app.episode_id(&user, pod, "Episode 1").await;
    feed_transcripts::run_due(app.db()).await.unwrap();
    assert_eq!(transcript_text(&app, ep).await.as_deref(), Some("First transcript words."));

    // Another link is due and replaces the stored text when it works.
    app.fixtures().serve_feed("changed.xml", feed(&b).to_xml());
    app.refresh().await;
    assert_eq!(mark_count(&app, ep, "TranscriptDue IS NOT NULL").await, Some(1));
    feed_transcripts::run_due(app.db()).await.unwrap();
    assert_eq!(transcript_text(&app, ep).await.as_deref(), Some("Second transcript words."));
    assert_eq!(mark_count(&app, ep, "TranscriptDue IS NULL").await, Some(1));

    // A failed refetch keeps the complete transcript and retries in a week.
    let missing = app.fixtures().url("t/missing.vtt");
    app.fixtures().serve_feed("changed.xml", feed(&missing).to_xml());
    app.refresh().await;
    feed_transcripts::run_due(app.db()).await.unwrap();
    assert_eq!(hits(&app, "t/missing.vtt"), 1);
    assert_eq!(transcript_text(&app, ep).await.as_deref(), Some("Second transcript words."));
    assert_eq!(
        sql::int(&app, r#"SELECT COUNT(*) FROM "EpisodeTranscripts" WHERE Source = 'feed' AND Status = 'complete'"#).await,
        Some(1)
    );
    assert_eq!(mark_count(&app, ep, "TranscriptDue IS NOT NULL AND TranscriptDue > NOW()").await, Some(1));
    feed_transcripts::run_due(app.db()).await.unwrap();
    assert_eq!(hits(&app, "t/missing.vtt"), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_query_string_change_does_not_refetch() {
    let app = TestApp::new().await;
    let user = app.user("listener").await;
    let base = app.fixtures().serve("t/a.vtt", Fixture::new("text/vtt", VTT_A));
    let one = format!("{base}?token=one");
    let two = format!("{base}?token=two");
    let url = app.fixtures().serve_feed("query.xml", feed(&one).to_xml());
    let pod = app.subscribe(&user, &url, 1).await;
    let ep = app.episode_id(&user, pod, "Episode 1").await;
    feed_transcripts::run_due(app.db()).await.unwrap();
    assert_eq!(hits(&app, "t/a.vtt"), 1);

    app.fixtures().serve_feed("query.xml", feed(&two).to_xml());
    app.refresh().await;
    assert_eq!(mark_count(&app, ep, "TranscriptDue IS NULL").await, Some(1), "same link, new token");
    feed_transcripts::run_due(app.db()).await.unwrap();
    assert_eq!(hits(&app, "t/a.vtt"), 1, "no refetch for a token change");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unrelated_tag_change_does_not_reset_a_retry() {
    let app = TestApp::new().await;
    let user = app.user("listener").await;
    let missing = app.fixtures().url("t/missing.vtt");
    let chapters = "https://cdn.example.invalid/chapters.json";
    let url = app.fixtures().serve_feed("retry.xml", feed(&missing).to_xml());
    let pod = app.subscribe(&user, &url, 1).await;
    let ep = app.episode_id(&user, pod, "Episode 1").await;
    feed_transcripts::run_due(app.db()).await.unwrap();
    sql::exec(&app, &format!(r#"UPDATE "Episodes" SET TranscriptDue = '2000-01-01 00:00:00' WHERE EpisodeID = {ep}"#)).await;

    // The feed now also publishes chapters, but the transcript link is unchanged.
    let xml = Feed::new("Retry Show")
        .episode(Episode::new(1).extra(&format!("{}{}", transcript_tag(&missing, "text/vtt"), format!("      <podcast:chapters url=\"{chapters}\" type=\"application/json+chapters\"/>\n"))))
        .to_xml();
    app.fixtures().serve_feed("retry.xml", xml);
    app.refresh().await;
    assert_eq!(
        mark_count(&app, ep, "TranscriptDue = '2000-01-01 00:00:00'").await,
        Some(1),
        "the pending retry keeps its old due time"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn removed_links_are_not_due_and_the_text_stays() {
    let app = TestApp::new().await;
    let user = app.user("listener").await;
    let a = app.fixtures().serve("t/a.vtt", Fixture::new("text/vtt", VTT_A));
    let url = app.fixtures().serve_feed("gone.xml", feed(&a).to_xml());
    let pod = app.subscribe(&user, &url, 1).await;
    let ep = app.episode_id(&user, pod, "Episode 1").await;
    feed_transcripts::run_due(app.db()).await.unwrap();
    assert_eq!(hits(&app, "t/a.vtt"), 1);

    app.fixtures().serve_feed("gone.xml", Feed::new("Queue Show").episode(Episode::new(1)).to_xml());
    app.refresh().await;
    assert_eq!(mark_count(&app, ep, "TranscriptDue IS NULL").await, Some(1));
    assert_eq!(transcript_text(&app, ep).await.as_deref(), Some("First transcript words."));
    feed_transcripts::run_due(app.db()).await.unwrap();
    assert_eq!(hits(&app, "t/a.vtt"), 1);

    // The feed brings the same link back: the text is still there.
    app.fixtures().serve_feed("gone.xml", feed(&a).to_xml());
    app.refresh().await;
    feed_transcripts::run_due(app.db()).await.unwrap();
    assert_eq!(hits(&app, "t/a.vtt"), 1, "a link that comes back is not fetched again");
}

#[tokio::test(flavor = "multi_thread")]
async fn links_that_come_back_are_due_without_a_transcript() {
    let app = TestApp::new().await;
    let user = app.user("listener").await;
    let missing = app.fixtures().url("t/missing.vtt");
    let url = app.fixtures().serve_feed("back.xml", feed(&missing).to_xml());
    app.subscribe(&user, &url, 1).await;
    feed_transcripts::run_due(app.db()).await.unwrap();

    app.fixtures().serve_feed("back.xml", Feed::new("Queue Show").episode(Episode::new(1)).to_xml());
    app.refresh().await;
    app.fixtures().serve_feed("back.xml", feed(&missing).to_xml());
    app.refresh().await;
    feed_transcripts::run_due(app.db()).await.unwrap();
    assert_eq!(hits(&app, "t/missing.vtt"), 2, "the failed try is not mistaken for a transcript");
}

/// Rows from before the due column are marked by migration 177, including failed rows.
#[tokio::test(flavor = "multi_thread")]
async fn migration_backfills_missing_transcripts() {
    let app = TestApp::new().await;
    let user = app.user("listener").await;
    let a = app.fixtures().serve("t/a.vtt", Fixture::new("text/vtt", VTT_A));
    let b = app.fixtures().serve("t/b.vtt", Fixture::new("text/vtt", VTT_B));
    let c = app.fixtures().serve("t/c.vtt", Fixture::new("text/vtt", VTT_A));
    let url = app.fixtures().serve_feed("old.xml", Feed::with_episodes("Old Show", 4).to_xml());
    let pod = app.subscribe(&user, &url, 4).await;
    let one = app.episode_id(&user, pod, "Episode 1").await;
    let two = app.episode_id(&user, pod, "Episode 2").await;
    let three = app.episode_id(&user, pod, "Episode 3").await;
    let four = app.episode_id(&user, pod, "Episode 4").await;
    for (id, link) in [(one, &a), (two, &b), (three, &c), (four, &a)] {
        set_links(&app, id, link).await;
    }
    let now = chrono::Utc::now().naive_utc();
    let failed = |id: i32, when: &chrono::NaiveDateTime| {
        let when = when.format("%Y-%m-%d %H:%M:%S").to_string();
        format!(
            r#"INSERT INTO "EpisodeTranscripts" (episodeid, source, status, createdat) VALUES ({id}, 'feed', 'failed', '{when}')"#
        )
    };
    sql::exec(&app, &failed(two, &(now - chrono::Duration::days(10)))).await;
    sql::exec(&app, &failed(three, &(now - chrono::Duration::days(1)))).await;
    sql::exec(
        &app,
        &format!(
            r#"INSERT INTO "EpisodeTranscripts" (episodeid, source, status, transcripttext) VALUES ({four}, 'feed', 'complete', 'kept text')"#
        ),
    )
    .await;
    // Simulate the old schema: no due column and no indexes.
    if app.backend() == Backend::Sqlite {
        for idx in ["idx_episodes_transcriptdue", "idx_episodes_feedid_video", "idx_episode_transcripts_complete_duration"] {
            sql::exec(&app, &format!(r#"DROP INDEX IF EXISTS "{idx}""#)).await;
        }
    }
    sql::exec(&app, r#"ALTER TABLE "Episodes" DROP COLUMN transcriptdue"#).await;
    if app.backend() == Backend::Postgres {
        // The marks are UTC, whatever zone the server is set to.
        let zone = "DO $$ BEGIN EXECUTE format('ALTER DATABASE %I SET timezone TO %L', current_database(), 'Asia/Tokyo'); END $$";
        sql::exec(&app, zone).await;
    }
    sql::rerun_migrations(&app, &["177"]).await;

    assert_eq!(mark_count(&app, one, "TranscriptDue IS NOT NULL AND TranscriptDue <= NOW()").await, Some(1), "no transcript: due now");
    assert_eq!(mark_count(&app, two, "TranscriptDue IS NOT NULL AND TranscriptDue <= NOW()").await, Some(1), "old failed row: due");
    assert_eq!(mark_count(&app, three, "TranscriptDue IS NOT NULL AND TranscriptDue > NOW()").await, Some(1), "recent failed row: due next week");
    assert_eq!(mark_count(&app, four, "TranscriptDue IS NULL").await, Some(1), "complete transcript: nothing due");

    // The SQLite backfill writes text timestamps the Rust side compares correctly: the two
    // due rows are fetched, the future one is not.
    feed_transcripts::run_due(app.db()).await.unwrap();
    assert_eq!(hits(&app, "t/a.vtt"), 1);
    assert_eq!(hits(&app, "t/b.vtt"), 1);
    assert_eq!(hits(&app, "t/c.vtt"), 0);
    assert_eq!(mark_count(&app, one, "TranscriptDue IS NULL").await, Some(1));
    assert_eq!(mark_count(&app, two, "TranscriptDue IS NULL").await, Some(1));
    assert_eq!(mark_count(&app, three, "TranscriptDue IS NOT NULL").await, Some(1));
}

#[tokio::test(flavor = "multi_thread")]
async fn links_that_change_during_a_fetch_stay_due() {
    let app = TestApp::new().await;
    let user = app.user("listener").await;
    let a = app.fixtures().serve("t/a.vtt", Fixture::new("text/vtt", VTT_A));
    let url = app.fixtures().serve_feed("race.xml", feed(&a).to_xml());
    let pod = app.subscribe(&user, &url, 1).await;
    let ep = app.episode_id(&user, pod, "Episode 1").await;

    // The fetch began with other links than the episode has now.
    let before = r#"[{"url":"https://old.example/x.vtt"}]"#;
    feed_transcripts::store(app.db(), ep, before, None, None).await.unwrap();
    assert_eq!(mark_count(&app, ep, "TranscriptDue <= NOW()").await, Some(1), "the new links are still due");
    feed_transcripts::run_due(app.db()).await.unwrap();
    assert_eq!(transcript_text(&app, ep).await.as_deref(), Some("First transcript words."));
}
