//! Finding podcasts without searching: what's popular, and what suits the library.

use std::collections::HashMap;

use serde::Deserialize;

use super::de::null_default;
use super::{ApiResult, DirectoryPodcast, HttpApi};

/// How many trending podcasts to ask for.
const TRENDING: usize = 40;

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Recommended {
    podcastindexid: Option<i64>,
    title: String,
    #[serde(deserialize_with = "null_default")]
    author: String,
    #[serde(deserialize_with = "null_default")]
    image: String,
    #[serde(deserialize_with = "null_default")]
    description: String,
    #[serde(deserialize_with = "null_default")]
    feedurl: String,
    categories: HashMap<String, String>,
}

impl HttpApi {
    /// What's popular now, in every category or one.
    pub async fn trending(&self, category: Option<&str>) -> ApiResult<Vec<DirectoryPodcast>> {
        let mut query = vec![("max", TRENDING.to_string())];
        if let Some(category) = category {
            query.push(("cat", category.to_string()));
        }
        let body: serde_json::Value = self.get("/api/data/proxy_trending", &query).await?;
        Ok(DirectoryPodcast::from_search(&body))
    }

    /// The directory's categories, by name.
    pub async fn directory_categories(&self) -> ApiResult<Vec<String>> {
        #[derive(Deserialize)]
        struct Category {
            #[serde(default)]
            name: String,
        }
        #[derive(Deserialize)]
        struct R {
            #[serde(default)]
            feeds: Vec<Category>,
        }
        let r: R = self.get("/api/data/proxy_categories", &[]).await?;
        Ok(r.feeds.into_iter().map(|c| c.name).collect())
    }

    /// Podcasts like the ones the user follows.
    pub async fn recommendations(&self) -> ApiResult<Vec<DirectoryPodcast>> {
        let found: Vec<Recommended> = self.get("/api/data/recommendations", &[]).await?;
        Ok(found
            .into_iter()
            .filter(|p| !p.feedurl.is_empty())
            .map(|p| DirectoryPodcast {
                title: p.title,
                author: p.author,
                description: p.description,
                feed_url: p.feedurl,
                artwork: p.image,
                website: String::new(),
                episode_count: 0,
                explicit: false,
                categories: p.categories.into_iter().collect(),
                index_id: p.podcastindexid,
            })
            .collect())
    }
}
