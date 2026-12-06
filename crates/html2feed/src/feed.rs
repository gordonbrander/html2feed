use crate::filter::canonical_url;
use crate::model::{CacheValidators, Feed, Item, JSON_FEED_VERSION, Source, SourceKind};
use crate::{Error, normalize_ws};
use feed_rs::model::Link;
use url::Url;

/// Parse RSS, Atom or JSON Feed bytes fetched from `url` into our `Feed`.
/// Entries without an id get their canonical first link as id.
pub fn parse_feed(body: &[u8], url: &Url) -> Result<Feed, Error> {
    let base = url.clone();
    let parser = feed_rs::parser::Builder::new()
        .base_uri(Some(url.as_str()))
        .id_generator(move |links, title, uri| match links.first() {
            Some(l) => canonical_url(&l.href, &base).unwrap_or_else(|| l.href.clone()),
            None => feed_rs::parser::generate_id(links, title, uri),
        })
        .build();
    // Bytes, not text: feed-rs honors the XML prolog encoding.
    let f = parser.parse(body).map_err(|source| Error::Feed {
        url: url.to_string(),
        source,
    })?;
    Ok(from_feed_rs(f, url))
}

fn main_link(links: &[Link], base: &Url) -> Option<String> {
    links
        .iter()
        .find(|l| matches!(l.rel.as_deref(), None | Some("alternate")))
        .or(links.first())
        .map(|l| {
            base.join(&l.href)
                .map_or_else(|_| l.href.clone(), String::from)
        })
}

/// Map feed-rs's model to ours. `url` is the fetched feed URL.
pub fn from_feed_rs(f: feed_rs::model::Feed, url: &Url) -> Feed {
    let title = f
        .title
        .map(|t| t.content.trim().to_string())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| url.host_str().unwrap_or("").to_string());
    let items = f
        .entries
        .into_iter()
        .map(|e| Item {
            id: e.id,
            url: main_link(&e.links, url),
            title: e
                .title
                .map(|t| normalize_ws(&t.content))
                .filter(|t| !t.is_empty()),
            date_published: e.published.or(e.updated).map(|d| d.timestamp()),
            summary: e
                .summary
                .map(|s| s.content.trim().to_string())
                .filter(|s| !s.is_empty()),
            content_html: e.content.and_then(|c| c.body),
        })
        .collect();
    Feed {
        version: JSON_FEED_VERSION,
        title,
        home_page_url: main_link(&f.links, url),
        feed_url: Some(url.to_string()),
        items,
        source: Source {
            source: SourceKind::Feed,
            source_url: url.to_string(),
            cache_validators: CacheValidators::default(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(name: &str, url: &str) -> Feed {
        let body = std::fs::read(format!(
            "{}/tests/fixtures/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap();
        parse_feed(&body, &Url::parse(url).unwrap()).unwrap()
    }

    #[test]
    fn rss2() {
        let f = parse("rss2.xml", "https://blog.example.com/rss.xml");
        assert_eq!(f.title, "Example Blog");
        assert_eq!(
            f.home_page_url.as_deref(),
            Some("https://blog.example.com/")
        );
        assert_eq!(
            f.feed_url.as_deref(),
            Some("https://blog.example.com/rss.xml")
        );
        assert_eq!(f.items.len(), 3);
        let a = &f.items[0];
        assert_eq!(a.id, "post-1");
        assert_eq!(a.url.as_deref(), Some("https://blog.example.com/posts/1"));
        assert_eq!(a.title.as_deref(), Some("First post"));
        assert_eq!(
            a.date_published.unwrap().to_string(),
            "2026-11-20T10:00:00Z"
        );
        assert_eq!(a.summary.as_deref(), Some("The first one."));
        // no guid → canonical link (fragment dropped)
        assert_eq!(f.items[1].id, "https://blog.example.com/posts/2");
    }

    #[test]
    fn atom() {
        let f = parse("atom.xml", "https://example.org/feed.atom");
        assert_eq!(f.title, "Atom Example");
        assert_eq!(f.items.len(), 2);
        assert_eq!(f.items[0].id, "urn:uuid:1");
        assert_eq!(
            f.items[0].url.as_deref(),
            Some("https://example.org/notes/one")
        );
        assert_eq!(
            f.items[0].date_published.unwrap().to_string(),
            "2026-11-01T00:00:00Z"
        );
        assert_eq!(f.items[0].content_html.as_deref(), Some("<p>Hello</p>"));
        // no id → its canonical (resolved) link
        assert_eq!(f.items[1].id, "https://example.org/notes/two");
        assert_eq!(
            f.items[1].url.as_deref(),
            Some("https://example.org/notes/two#frag")
        );
        // updated used when no published
        assert_eq!(
            f.items[1].date_published.unwrap().to_string(),
            "2026-10-15T12:30:00Z"
        );
    }

    #[test]
    fn json_feed() {
        let f = parse("feed.json", "https://j.example.com/feed.json");
        assert_eq!(f.title, "JSON Example");
        assert_eq!(f.items.len(), 2);
        assert_eq!(f.items[0].id, "j1");
        assert_eq!(f.items[0].url.as_deref(), Some("https://j.example.com/j1"));
        assert_eq!(f.items[0].title.as_deref(), Some("Json one"));
        assert_eq!(
            f.items[0].date_published.unwrap().to_string(),
            "2026-11-05T08:00:00Z"
        );
    }

    #[test]
    fn garbage_is_feed_error() {
        let err = parse_feed(b"hello", &Url::parse("https://x.com/").unwrap()).unwrap_err();
        assert!(matches!(err, Error::Feed { .. }), "{err}");
    }
}
