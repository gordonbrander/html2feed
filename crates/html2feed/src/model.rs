use jiff::Timestamp;
use serde::Serialize;

/// The JSON Feed version URL. Used for `Feed::version`.
pub const JSON_FEED_VERSION: &str = "https://jsonfeed.org/version/1.1";

/// A JSON Feed 1.1 document, plus an `_html2feed` extension saying where the
/// items came from.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Feed {
    /// The JSON Feed version URL.
    pub version: &'static str,
    /// The feed title.
    pub title: String,
    /// The site's home page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub home_page_url: Option<String>,
    /// The URL of the feed itself.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub feed_url: Option<String>,
    /// The feed items.
    pub items: Vec<Item>,
    /// Where the items came from.
    #[serde(rename = "_html2feed")]
    pub source: Source,
}

/// One feed item.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Item {
    /// A stable id. The canonical URL, or the source feed's own id.
    pub id: String,
    /// The item's URL.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// The item's title.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// When the item was published.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date_published: Option<Timestamp>,
    /// A short summary.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// The item's content, as HTML.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_html: Option<String>,
}

/// Where a feed's items came from.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Source {
    /// How the items were found.
    pub source: SourceKind,
    /// The URL whose body produced the items.
    pub source_url: String,
    /// The response's cache validators, for a conditional request next
    /// time. Set only when the URL itself was a feed.
    #[serde(skip_serializing_if = "CacheValidators::is_empty")]
    pub cache_validators: CacheValidators,
}

/// A response's `ETag` and `Last-Modified` headers, verbatim. Sent back in
/// [`Options::cache_validators`](crate::Options::cache_validators), they turn the next
/// fetch into a conditional request, which is [`Error::NotModified`](crate::Error::NotModified)
/// when nothing changed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct CacheValidators {
    /// The `ETag` header, sent back as `If-None-Match`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
    /// The `Last-Modified` header, sent back as `If-Modified-Since`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_modified: Option<String>,
}

impl CacheValidators {
    /// Neither header is set.
    pub fn is_empty(&self) -> bool {
        self.etag.is_none() && self.last_modified.is_none()
    }
}

/// How the items were found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    /// The URL itself was a feed.
    Feed,
    /// An HTML page linked to a feed via `rel="alternate"`.
    Discovered,
    /// Links scraped from an HTML page.
    Scrape,
    /// URLs read from a sitemap.
    Sitemap,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_to_json_feed() {
        let feed = Feed {
            version: JSON_FEED_VERSION,
            title: "Research \\ Anthropic".into(),
            home_page_url: Some("https://www.anthropic.com/research".into()),
            feed_url: None,
            items: vec![Item {
                id: "https://www.anthropic.com/research/foo".into(),
                url: Some("https://www.anthropic.com/research/foo".into()),
                title: Some("Foo".into()),
                date_published: Some("2026-11-20T00:00:00Z".parse().unwrap()),
                ..Item::default()
            }],
            source: Source {
                source: SourceKind::Scrape,
                source_url: "https://www.anthropic.com/research".into(),
                cache_validators: CacheValidators::default(),
            },
        };
        assert_eq!(
            serde_json::to_string(&feed).unwrap(),
            r#"{"version":"https://jsonfeed.org/version/1.1","title":"Research \\ Anthropic","home_page_url":"https://www.anthropic.com/research","items":[{"id":"https://www.anthropic.com/research/foo","url":"https://www.anthropic.com/research/foo","title":"Foo","date_published":"2026-11-20T00:00:00Z"}],"_html2feed":{"source":"scrape","source_url":"https://www.anthropic.com/research"}}"#
        );
    }
}
