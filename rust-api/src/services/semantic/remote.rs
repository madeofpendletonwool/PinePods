//! Embeddings from any OpenAI-compatible `POST {base}/embeddings` endpoint (OpenAI, Ollama,
//! LM Studio, llama.cpp, vLLM, ...). Everything indexed goes there, so it's only ever the address
//! the admin entered: redirects aren't followed, and private addresses have to be trusted first
//! (`url_guard`). What it answers with isn't logged, as it may repeat the texts.

use std::time::Duration;

use serde::Deserialize;
use serde_json::json;

use crate::database::{semantic::EmbeddingModel, DatabasePool};
use crate::services::ai_client::{EmbedError, EmbedKind};
use crate::services::{http, url_guard};

const TRY_TIMEOUT: Duration = Duration::from_secs(60);
/// Longer vectors than any model has.
const MOST_DIMENSIONS: usize = 8192;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remote {
    url: String,
    pub model: String,
    api_key: Option<String>,
    asked_dimensions: Option<i32>,
    /// Unknown until it was tried.
    pub dimensions: Option<i32>,
}

/// The address without what's added to it.
pub fn base_url(url: &str) -> String {
    let url = url.trim_end_matches('/');
    url.strip_suffix("/embeddings").unwrap_or(url).trim_end_matches('/').to_string()
}

/// What a model wants in front of a question and of a passage, from its model card. Without it many
/// find much less.
fn prefixes(model: &str) -> (&'static str, &'static str) {
    const TASK: &str = "Instruct: Given a web search query, retrieve relevant passages that answer the query\nQuery: ";
    let model = model.to_lowercase();
    let has = |part: &str| model.contains(part);
    if has("e5-") && has("instruct") || has("qwen3-embedding") {
        (TASK, "")
    } else if has("e5-") {
        ("query: ", "passage: ")
    } else if has("nomic-embed-text") {
        ("search_query: ", "search_document: ")
    } else if has("embeddinggemma") {
        ("task: search result | query: ", "title: none | text: ")
    } else if has("mxbai-embed") {
        ("Represent this sentence for searching relevant passages: ", "")
    } else if has("arctic-embed2") || has("arctic-embed") && has("v2") {
        ("query: ", "")
    } else {
        ("", "")
    }
}

#[derive(Deserialize)]
struct Reply {
    data: Vec<Item>,
}

#[derive(Deserialize)]
struct Item {
    #[serde(default)]
    index: Option<usize>,
    embedding: Vec<f32>,
}

/// The vectors in the order of the texts, whatever order they came in.
fn in_order(reply: Reply, texts: usize) -> Option<Vec<Vec<f32>>> {
    let mut out = vec![Vec::new(); texts];
    if reply.data.len() != texts {
        return None;
    }
    for (i, item) in reply.data.into_iter().enumerate() {
        *out.get_mut(item.index.unwrap_or(i))? = item.embedding;
    }
    out.iter().all(|v| !v.is_empty()).then_some(out)
}

impl Remote {
    /// None when something is missing, or the key can't be read.
    pub async fn from_settings(db: &DatabasePool, m: &EmbeddingModel) -> Option<Remote> {
        let api_key = match &m.api_key {
            Some(stored) => Some(db.decrypt_password(stored).await.ok()?),
            None => None,
        };
        Some(Remote {
            url: m.url.clone()?,
            model: m.model.clone()?,
            api_key,
            asked_dimensions: m.asked_dimensions,
            dimensions: m.dimensions,
        })
    }

    pub async fn embed(&self, kind: EmbedKind, texts: &[String], timeout: Duration) -> Result<Vec<Vec<f32>>, EmbedError> {
        let unreachable = |e: reqwest::Error| EmbedError::Unreachable(e.without_url().to_string());
        url_guard::ensure_safe_public_url_async(&self.url).await.map_err(EmbedError::Unreachable)?;
        let client = url_guard::guarded_client()
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(http::PINEPODS_USER_AGENT)
            .connect_timeout(Duration::from_secs(10))
            .timeout(timeout)
            .build()
            .map_err(unreachable)?;
        let (question, passage) = prefixes(&self.model);
        let prefix = if kind == EmbedKind::Query { question } else { passage };
        let mut body = json!({ "model": self.model, "input": texts.iter().map(|t| format!("{prefix}{t}")).collect::<Vec<_>>() });
        if let Some(n) = self.asked_dimensions {
            body["dimensions"] = json!(n);
        }
        let mut request = client.post(format!("{}/embeddings", self.url)).json(&body);
        if let Some(key) = &self.api_key {
            request = request.bearer_auth(key);
        }
        let response = request.send().await.map_err(unreachable)?;
        match response.status().as_u16() {
            200..=299 => {}
            // Too much at once, or trouble of its own: that passes.
            status @ (408 | 429 | 500..=599) => return Err(EmbedError::Unreachable(format!("status {status}"))),
            status @ (400 | 413 | 422) => return Err(EmbedError::Failed(format!("status {status}"))),
            status => return Err(EmbedError::Refused(status)),
        }
        let body = response.bytes().await.map_err(unreachable)?;
        let vectors = serde_json::from_slice::<Reply>(&body)
            .ok()
            .and_then(|reply| in_order(reply, texts.len()))
            .ok_or_else(|| EmbedError::Failed("unreadable vectors".to_string()))?;
        if self.dimensions.is_some_and(|n| vectors.iter().any(|v| v.len() != n as usize)) {
            return Err(EmbedError::Failed("its vectors have another length than before".to_string()));
        }
        Ok(vectors)
    }

    /// How long its vectors are, or what's wrong with it, for the admin.
    pub async fn try_out(&self) -> Result<i32, String> {
        url_guard::ensure_safe_public_url_async(&self.url)
            .await
            .map_err(|e| format!("{e} An address in your own network has to be added to the trusted networks first."))?;
        let found = self.embed(EmbedKind::Query, &["Is this working?".to_string()], TRY_TIMEOUT).await.map_err(|e| match e {
            EmbedError::Unreachable(e) => format!("The server can't be reached or is having trouble: {e}"),
            EmbedError::Refused(401 | 403) => "The server refuses the API key.".to_string(),
            EmbedError::Refused(404) => "The server has no embeddings at this address, or doesn't know the model.".to_string(),
            EmbedError::Refused(status) => format!("The server refuses with status {status}."),
            EmbedError::Failed(e) => format!("The server doesn't answer with embeddings: {e}"),
        })?;
        match found.first().map_or(0, Vec::len) {
            n @ 1..=MOST_DIMENSIONS => Ok(n as i32),
            _ => Err("The server's vectors can't be used.".to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_address_may_have_the_endpoint_in_it() {
        for url in ["http://a/v1", "http://a/v1/", "http://a/v1/embeddings", "http://a/v1/embeddings/"] {
            assert_eq!(base_url(url), "http://a/v1");
        }
    }

    #[test]
    fn models_get_the_prefixes_they_were_trained_with() {
        assert_eq!(prefixes("intfloat/multilingual-e5-small"), ("query: ", "passage: "));
        assert_eq!(prefixes("multilingual-e5-large-instruct").1, "");
        assert_eq!(prefixes("nomic-embed-text:latest"), ("search_query: ", "search_document: "));
        assert_eq!(prefixes("snowflake-arctic-embed2"), ("query: ", ""));
        assert_eq!(prefixes("text-embedding-3-small"), ("", ""));
    }

    #[test]
    fn vectors_are_put_in_the_order_of_the_texts() {
        let read = |json: &str, n| in_order(serde_json::from_str(json).unwrap(), n);
        let found = read(r#"{"data":[{"index":1,"embedding":[2]},{"index":0,"embedding":[1]}]}"#, 2);
        assert_eq!(found, Some(vec![vec![1.0], vec![2.0]]));
        assert_eq!(read(r#"{"data":[{"embedding":[1]}]}"#, 2), None);
        assert_eq!(read(r#"{"data":[{"index":0,"embedding":[1]},{"index":0,"embedding":[1]}]}"#, 2), None);
        assert_eq!(read(r#"{"data":[{"index":7,"embedding":[1]}]}"#, 1), None);
    }
}
