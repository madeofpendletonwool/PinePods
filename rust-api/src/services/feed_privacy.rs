//! Telling private feeds from public ones, so a feed address that carries a secret (a
//! membership token, a password) is never sent to an outside service.

/// Query keys that never carry a secret.
const PLAIN_QUERY_KEYS: &[&str] = &["format", "type", "output", "fmt", "feed", "lang", "language"];

/// Path segments that mark a members-only feed.
const PRIVATE_SEGMENTS: &[&str] = &["private", "premium", "members", "member", "subscriber", "subscribers", "token", "auth"];

/// Hosts that only serve paid feeds.
const PREMIUM_HOSTS: &[&str] = &["patreon.com", "supercast.com", "memberful.com", "glow.fm", "supportingcast.fm", "supporter.fm"];

/// True when the feed has stored credentials or its address looks like it carries a secret.
/// Anything unclear counts as private.
pub fn is_private_feed(url: &str, username: Option<&str>, password: Option<&str>) -> bool {
    let has = |s: Option<&str>| s.is_some_and(|s| !s.trim().is_empty());
    if has(username) || has(password) {
        return true;
    }
    let Ok(u) = url::Url::parse(url.trim()) else { return true };
    if !matches!(u.scheme(), "http" | "https") || !u.username().is_empty() || u.password().is_some() {
        return true;
    }
    let host = u.host_str().unwrap_or_default().to_ascii_lowercase();
    if PREMIUM_HOSTS.iter().any(|h| host == *h || host.ends_with(&format!(".{h}"))) {
        return true;
    }
    if u.query_pairs().any(|(k, v)| !PLAIN_QUERY_KEYS.contains(&k.to_ascii_lowercase().as_str()) || looks_like_token(&v)) {
        return true;
    }
    if u.query().is_some_and(|q| !q.is_empty()) && u.query_pairs().next().is_none() {
        return true;
    }
    u.path_segments().into_iter().flatten().any(|seg| {
        let seg = seg.to_ascii_lowercase();
        let stem = seg.rsplit_once('.').map_or(seg.as_str(), |(s, _)| s);
        PRIVATE_SEGMENTS.contains(&stem) || looks_like_token(stem)
    })
}

/// Whether a web page's address can be shown to strangers: no login or token in it.
pub fn is_plain_link(url: &str) -> bool {
    const SECRET_KEYS: &[&str] = &["token", "auth", "key", "secret", "password", "signature", "sig", "session"];
    let Ok(u) = url::Url::parse(url) else { return false };
    matches!(u.scheme(), "http" | "https")
        && u.username().is_empty()
        && u.password().is_none()
        && !u.query_pairs().any(|(k, v)| {
            let k = k.to_ascii_lowercase();
            SECRET_KEYS.iter().any(|s| k.contains(s)) || looks_like_token(&v)
        })
        && !u.path_segments().into_iter().flatten().any(looks_like_token)
}

/// A long run of letters and digits with no separators: a key, not a name or a UUID.
fn looks_like_token(s: &str) -> bool {
    s.len() >= 24
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && s.chars().any(|c| c.is_ascii_digit())
        && s.chars().any(|c| c.is_ascii_alphabetic())
}

#[cfg(test)]
mod tests {
    use super::{is_plain_link, is_private_feed};

    fn private(url: &str) -> bool {
        is_private_feed(url, None, None)
    }

    #[test]
    fn public_feeds() {
        for url in [
            "https://feeds.megaphone.fm/ADL9840290619",
            "https://feeds.simplecast.com/54nAGcIl",
            "https://anchor.fm/s/1234abcd/podcast/rss",
            "https://www.omnycontent.com/d/playlist/e73c998e-6e60-432f-8610-ae210140c5b1/A91018A4-EA4F-4130-BF55-AE270180C327/44710ECC-10BB-48D1-93C7-AE270180C33E/podcast.rss",
            "https://feeds.buzzsprout.com/123456.rss",
            "https://feed.podbean.com/show/feed.xml",
            "http://feeds.feedburner.com/show?format=xml",
            "https://example.com/podcast.xml",
        ] {
            assert!(!private(url), "{url}");
        }
    }

    #[test]
    fn private_feeds() {
        for url in [
            "https://www.patreon.com/rss/creator?auth=abc",
            "https://show.supercast.com/feeds/aB3dE5gH7jK9mN1pQ3sT5vX7",
            "https://api.substack.com/feed/podcast/123/private/2b1c-uuid.rss",
            "https://example.com/feed.xml?token=whatever",
            "https://example.com/feed.xml?key",
            "https://user:pass@example.com/feed.xml",
            "https://example.com/feeds/9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08.xml",
            "not a url",
            "ftp://example.com/feed.xml",
        ] {
            assert!(private(url), "{url}");
        }
    }

    #[test]
    fn links_with_secrets_are_not_plain() {
        for url in ["https://show.example/episodes/12-the-one", "https://show.example/?p=123", "http://show.example/a"] {
            assert!(is_plain_link(url), "{url}");
        }
        for url in [
            "https://me:pw@show.example/12",
            "https://show.example/12?access_token=abc",
            "https://show.example/12?u=aB3dE5gH7jK9mN1pQ3sT5vX7",
            "https://show.example/aB3dE5gH7jK9mN1pQ3sT5vX7/12",
            "javascript:alert(1)",
            "/12",
        ] {
            assert!(!is_plain_link(url), "{url}");
        }
    }

    #[test]
    fn stored_credentials_make_it_private() {
        assert!(is_private_feed("https://example.com/feed.xml", Some("me"), None));
        assert!(is_private_feed("https://example.com/feed.xml", None, Some("pw")));
        assert!(!is_private_feed("https://example.com/feed.xml", Some(""), Some(" ")));
    }
}
