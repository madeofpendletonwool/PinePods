//! What else is about the same thing: moments that fit a search although they don't have its words,
//! and episodes like another. Both are empty where searching by meaning is off or has no index.

use std::collections::HashMap;
use std::time::Instant;

use tracing::{debug, info};

use super::{alike, vectors, Embedder};
use crate::database::ask::{AskEpisode, AskScope, ReadableTranscript};
use crate::error::{AppError, AppResult};
use crate::services::ask::passages;
use crate::services::transcript_search::{find_moments, parse_query, Term};
use crate::AppState;

/// Passages looked at for a search, and how many of one episode. Some have the words and are left out.
const LOOKED_AT: (usize, usize) = (30, 3);
/// Moments shown of one episode.
const PER_EPISODE: usize = 2;
const QUERY_CHARS: usize = 500;
/// Two episodes less alike than this have little more to do with each other than any two. (Of random
/// pairs in a library of 1,000 episodes, 95% are below 0.17 and 99% below 0.28.)
const ALIKE_ENOUGH: f32 = 0.25;
/// How many episodes a podcast needs before its own average counts for more than everybody's.
const PODCAST_WEIGHT: f32 = 3.0;
/// Transcripts whose centre is worked out at a time.
const CENTRES_AT_ONCE: i64 = 50;

/// A stretch of an episode.
#[derive(Debug, Clone, serde::Serialize, utoipa::ToSchema)]
pub struct RelatedMoment {
    pub episode: AskEpisode,
    /// `generated`, `feed` or `upload`.
    pub source: String,
    /// Seconds into the episode; null for transcripts without timings.
    pub start: Option<f64>,
    pub text: String,
}

/// What to look for: the search without its quotes and excluded words.
fn wording(query: &str, terms: &[Term]) -> String {
    let words = if terms.iter().any(|t| t.negate) {
        terms.iter().filter(|t| !t.negate).map(|t| t.text.as_str()).collect::<Vec<_>>().join(" ")
    } else {
        query.replace('"', " ")
    };
    words.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(QUERY_CHARS).collect()
}

/// Whether searching for the words finds `text`, or excludes it.
fn by_words(text: &str, terms: &[Term]) -> bool {
    let said = |t: &Term| find_moments(None, Some(text), &[Term { negate: false, ..t.clone() }], 1).1 > 0;
    terms.iter().filter(|t| !t.negate).all(said) || terms.iter().any(|t| t.negate && said(t))
}

/// Moments of the user's episodes about what `query` says, best first, without those that searching
/// for its words finds.
pub async fn moments(state: &AppState, user_id: i32, query: &str, limit: usize) -> AppResult<Vec<RelatedMoment>> {
    let terms = parse_query(query);
    if terms.iter().all(|t| t.negate) || !state.db_pool.semantic_settings().await?.enabled {
        return Ok(Vec::new());
    }
    let transcripts = state.db_pool.readable_transcripts(user_id, AskScope::Library).await?;
    let ids: Vec<i32> = transcripts.iter().map(|t| t.transcript_id).collect();
    let hits = alike(state, &ids, &wording(query, &terms), LOOKED_AT.0, LOOKED_AT.1).await;
    let by_id: HashMap<i32, &ReadableTranscript> = transcripts.iter().map(|t| (t.transcript_id, t)).collect();
    let mut lines: HashMap<i32, Vec<passages::Line>> = HashMap::new();
    let (mut found, mut shown): (Vec<(&ReadableTranscript, Option<f64>, String)>, HashMap<i32, usize>) = Default::default();
    for hit in hits {
        if found.len() == limit {
            break;
        }
        let Some(t) = by_id.get(&hit.transcript_id) else { continue };
        if shown.get(&t.episode_id).is_some_and(|n| *n >= PER_EPISODE) {
            continue;
        }
        if !lines.contains_key(&hit.transcript_id) {
            let Some((text, segments)) = state.db_pool.readable_transcript_text(user_id, hit.transcript_id).await? else { continue };
            let read = tokio::task::spawn_blocking(move || passages::lines(segments.as_deref(), text.as_deref()))
                .await
                .map_err(|e| AppError::internal(e.to_string()))?;
            lines.insert(hit.transcript_id, read);
        }
        let Some((start, text)) = passages::passage(&lines[&hit.transcript_id], hit.passage) else { continue };
        if by_words(&text, &terms) {
            continue;
        }
        *shown.entry(t.episode_id).or_default() += 1;
        found.push((t, start, text));
    }
    let ids: Vec<i32> = found.iter().map(|(t, ..)| t.episode_id).collect();
    let episodes = state.db_pool.ask_episodes(user_id, &ids).await?;
    Ok(found
        .into_iter()
        .filter_map(|(t, start, text)| {
            let episode = episodes.iter().find(|e| e.episode_id == t.episode_id)?.clone();
            Some(RelatedMoment { episode, source: t.source.clone(), start, text })
        })
        .collect())
}

/// One transcript's centre, with what it's compared by.
struct Centre {
    episode_id: i32,
    podcast_id: i32,
    values: Vec<f32>,
}

/// Episodes most like `episode_id`, best first. What sets an episode apart from the others of its
/// podcast counts: otherwise the closest are always the same people talking the same way.
fn most_alike(mut centres: Vec<Centre>, episode_id: i32, limit: usize) -> Vec<i32> {
    let Some(dimensions) = centres.iter().find(|c| c.episode_id == episode_id).map(|c| c.values.len()) else { return Vec::new() };
    centres.retain(|c| c.values.len() == dimensions);
    let add = |sum: &mut Vec<f32>, values: &[f32]| sum.iter_mut().zip(values).for_each(|(s, v)| *s += v);
    let mut all = vec![0.0f32; dimensions];
    let mut podcasts: HashMap<i32, (f32, Vec<f32>)> = HashMap::new();
    for c in &centres {
        add(&mut all, &c.values);
        let (n, sum) = podcasts.entry(c.podcast_id).or_insert_with(|| (0.0, vec![0.0; dimensions]));
        *n += 1.0;
        add(sum, &c.values);
    }
    all.iter_mut().for_each(|v| *v /= centres.len() as f32);
    for c in &mut centres {
        let (n, sum) = &podcasts[&c.podcast_id];
        for ((v, s), a) in c.values.iter_mut().zip(sum).zip(&all) {
            *v -= (s + PODCAST_WEIGHT * a) / (n + PODCAST_WEIGHT);
        }
        let length = c.values.iter().map(|v| v * v).sum::<f32>().sqrt();
        if length > 1e-3 {
            c.values.iter_mut().for_each(|v| *v /= length);
        } else {
            c.values.iter_mut().for_each(|v| *v = 0.0);
        }
    }
    let Some(this) = centres.iter().find(|c| c.episode_id == episode_id) else { return Vec::new() };
    let mut found: Vec<(f32, i32)> = centres
        .iter()
        .filter(|c| c.episode_id != episode_id)
        .map(|c| (c.values.iter().zip(&this.values).map(|(a, b)| a * b).sum(), c.episode_id))
        .filter(|(likeness, _)| *likeness >= ALIKE_ENOUGH)
        .collect();
    found.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)));
    found.into_iter().take(limit).map(|(_, id)| id).collect()
}

/// Other episodes of the user's podcasts that are about the same, best first. The model isn't
/// needed for this, only the index.
pub async fn episodes(state: &AppState, user_id: i32, episode_id: i32, limit: usize) -> AppResult<Vec<AskEpisode>> {
    let db = &state.db_pool;
    if !state.ai_available.is_enabled() || !db.semantic_settings().await?.enabled {
        return Ok(Vec::new());
    }
    // This one may be of a podcast the user looked at without following it.
    let mut transcripts = db.readable_transcripts(user_id, AskScope::Episode(episode_id)).await?;
    let Some(model) = (match transcripts.first() {
        Some(t) => db.transcript_model(t.transcript_id).await?,
        None => None,
    }) else {
        return Ok(Vec::new());
    };
    transcripts.extend(db.readable_transcripts(user_id, AskScope::Library).await?.into_iter().filter(|t| t.episode_id != episode_id));
    let by_id: HashMap<i32, (i32, i32)> = transcripts.iter().map(|t| (t.transcript_id, (t.episode_id, t.podcast_id))).collect();
    let ids: Vec<i32> = transcripts.iter().map(|t| t.transcript_id).collect();
    let stored = db.transcript_centres(&model, &ids).await?;
    let hidden = db.hidden_episodes(user_id).await?;
    let best = tokio::task::spawn_blocking(move || {
        let centres = stored
            .into_iter()
            .filter_map(|(id, centre)| {
                let (id, podcast_id) = *by_id.get(&id)?;
                let values = centre.iter().map(|v| f32::from(*v as i8) / 127.0).collect();
                (id == episode_id || !hidden.contains(&id)).then_some(Centre { episode_id: id, podcast_id, values })
            })
            .collect();
        most_alike(centres, episode_id, limit)
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))?;
    let mut episodes = db.ask_episodes(user_id, &best).await?;
    episodes.sort_by_key(|e| best.iter().position(|id| *id == e.episode_id));
    Ok(episodes)
}

/// Work out the centres of transcripts that were indexed before there were any.
pub(super) async fn fill_in_centres(state: &AppState, embedder: &Embedder) -> AppResult<()> {
    let (began, mut done) = (Instant::now(), 0);
    loop {
        let some = state.db_pool.vectors_without_centre(&embedder.key, CENTRES_AT_ONCE).await?;
        if some.is_empty() {
            break;
        }
        for (id, dimensions, stored) in some {
            state.db_pool.store_centre(id, &embedder.key, vectors::centre(&stored, dimensions as usize)).await?;
            done += 1;
        }
    }
    if done > 0 {
        info!("Prepared {} indexed transcripts for finding similar episodes in {:.0}s", done, began.elapsed().as_secs_f64());
    } else {
        debug!("All indexed transcripts are ready for finding similar episodes");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_search_is_looked_for_without_its_operators() {
        let looked_for = |q: &str| wording(q, &parse_query(q));
        assert_eq!(looked_for("  \"burning out\" at work? "), "burning out at work?");
        assert_eq!(looked_for("Bread -\"rye flour\" baking"), "bread baking");
    }

    #[test]
    fn what_the_words_find_isnt_a_related_moment() {
        let found = |q: &str| by_words("We baked a loaf of rye.", &parse_query(q));
        assert!(found("rye loaf"));
        assert!(!found("rye bread"));
        assert!(found("bread -rye"), "excluded");
        assert!(!found("bread -wheat"));
    }

    fn centre(episode_id: i32, podcast_id: i32, values: [f32; 4]) -> Centre {
        Centre { episode_id, podcast_id, values: values.to_vec() }
    }

    #[test]
    fn the_subject_counts_and_not_the_podcast() {
        // The third value is how podcast 1 sounds, the last one how podcast 2 does.
        let mut all = vec![centre(1, 1, [1.0, 0.0, 3.0, 0.0]), centre(2, 2, [1.0, 0.0, 0.0, 3.0])];
        for i in 0..20 {
            all.push(centre(10 + i, 1, [0.0, 1.0, 3.0, 0.0]));
            all.push(centre(40 + i, 2, [0.0, 1.0, 0.0, 3.0]));
        }
        assert_eq!(most_alike(all, 1, 5), [2]);
    }

    #[test]
    fn nothing_is_alike_in_a_library_of_one_or_two() {
        assert!(most_alike(vec![centre(1, 1, [1.0, 0.0, 0.0, 0.0])], 1, 5).is_empty());
        assert!(most_alike(vec![centre(1, 1, [1.0, 0.0, 0.0, 0.0]), centre(2, 2, [0.9, 0.1, 0.0, 0.0])], 1, 5).is_empty());
        assert!(most_alike(vec![centre(2, 1, [1.0, 0.0, 0.0, 0.0])], 1, 5).is_empty(), "not indexed");
    }
}
