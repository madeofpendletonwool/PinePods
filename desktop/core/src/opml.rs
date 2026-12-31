//! Reading OPML subscription lists, for importing them.

/// A feed listed in an OPML file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpmlFeed {
    pub title: String,
    pub url: String,
}

/// The feeds in an OPML document, in order, without duplicates. Outlines without a
/// feed URL (folders) are skipped, but the feeds inside them are kept.
pub fn parse(text: &str) -> Result<Vec<OpmlFeed>, String> {
    let doc = roxmltree::Document::parse(text).map_err(|e| e.to_string())?;
    let mut feeds: Vec<OpmlFeed> = Vec::new();
    for node in doc.descendants().filter(|n| n.has_tag_name("outline")) {
        let Some(url) = node
            .attribute("xmlUrl")
            .or_else(|| node.attribute("xmlurl"))
            .map(str::trim)
            .filter(|u| !u.is_empty())
        else {
            continue;
        };
        if feeds.iter().any(|f| f.url == url) {
            continue;
        }
        let title = node
            .attribute("title")
            .filter(|t| !t.trim().is_empty())
            .or_else(|| node.attribute("text"))
            .unwrap_or(url)
            .trim()
            .to_string();
        feeds.push(OpmlFeed {
            title,
            url: url.to_string(),
        });
    }
    Ok(feeds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_feeds_inside_folders() {
        let text = r#"<?xml version="1.0"?>
<opml version="2.0"><head><title>Subs</title></head><body>
  <outline text="News">
    <outline type="rss" text="Planet Money" xmlUrl="https://feeds.npr.org/510289/podcast.xml"/>
  </outline>
  <outline type="rss" title="Cortex" text="ignored" xmlUrl=" https://www.relay.fm/cortex/feed "/>
  <outline type="rss" text="Again" xmlUrl="https://www.relay.fm/cortex/feed"/>
</body></opml>"#;
        let feeds = parse(text).unwrap();
        assert_eq!(
            feeds,
            vec![
                OpmlFeed {
                    title: "Planet Money".into(),
                    url: "https://feeds.npr.org/510289/podcast.xml".into(),
                },
                OpmlFeed {
                    title: "Cortex".into(),
                    url: "https://www.relay.fm/cortex/feed".into(),
                },
            ]
        );
    }

    #[test]
    fn rejects_text_that_is_not_xml() {
        assert!(parse("not opml").is_err());
    }
}
