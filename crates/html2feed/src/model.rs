use jiff::Timestamp;
use serde::Serialize;

pub const JSON_FEED_VERSION: &str = "https://jsonfeed.org/version/1.1";

/// A JSON Feed 1.1 document, plus an `_html2feed` extension saying where the
/// items came from.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Feed {
    pub version: &'static str,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub home_page_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub feed_url: Option<String>,
    pub items: Vec<Item>,
    #[serde(rename = "_html2feed")]
    pub source: Source,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Item {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date_published: Option<Timestamp>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_html: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Source {
    pub source: SourceKind,
    /// The URL whose body produced the items.
    pub source_url: String,
}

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
            },
        };
        assert_eq!(
            serde_json::to_string(&feed).unwrap(),
            r#"{"version":"https://jsonfeed.org/version/1.1","title":"Research \\ Anthropic","home_page_url":"https://www.anthropic.com/research","items":[{"id":"https://www.anthropic.com/research/foo","url":"https://www.anthropic.com/research/foo","title":"Foo","date_published":"2026-11-20T00:00:00Z"}],"_html2feed":{"source":"scrape","source_url":"https://www.anthropic.com/research"}}"#
        );
    }
}
