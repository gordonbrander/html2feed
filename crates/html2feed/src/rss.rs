use crate::model::Feed;
use jiff::tz::TimeZone;

const CONTENT_NS: &str = "http://purl.org/rss/1.0/modules/content/";

/// The feed as an RSS 2.0 document. The `_html2feed` source extension is
/// dropped; JSON Feed is the lossless format.
pub fn to_rss(feed: &Feed) -> String {
    let items = feed
        .items
        .iter()
        .map(|i| ::rss::Item {
            title: i.title.clone(),
            link: i.url.clone(),
            guid: Some(::rss::Guid {
                value: i.id.clone(),
                permalink: i.url.as_deref() == Some(i.id.as_str()),
            }),
            pub_date: i.date_published.and_then(|ts| {
                jiff::fmt::rfc2822::to_string(&ts.to_zoned_datetime(TimeZone::UTC)).ok()
            }),
            description: i.summary.clone(),
            content: i.content_html.clone(),
            ..Default::default()
        })
        .collect();
    ::rss::Channel {
        title: feed.title.clone(),
        link: feed
            .home_page_url
            .clone()
            .unwrap_or_else(|| feed.source.source_url.clone()),
        description: feed.title.clone(),
        namespaces: [("content".to_string(), CONTENT_NS.to_string())].into(),
        items,
        ..Default::default()
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Item, JSON_FEED_VERSION, Source, SourceKind};
    use crate::parse_feed;
    use url::Url;

    #[test]
    fn round_trips_through_parse_feed() {
        let feed = Feed {
            version: JSON_FEED_VERSION,
            title: "Blog & <Notes>".into(),
            home_page_url: Some("https://a.com/".into()),
            feed_url: None,
            items: vec![
                Item {
                    id: "https://a.com/1".into(),
                    url: Some("https://a.com/1".into()),
                    title: Some("One".into()),
                    date_published: Some("2026-11-20T10:00:00Z".parse().unwrap()),
                    summary: Some("Sum".into()),
                    content_html: Some("<p>Hi</p>".into()),
                },
                Item {
                    id: "https://a.com/2".into(),
                    url: Some("https://a.com/2".into()),
                    title: Some("Two".into()),
                    ..Item::default()
                },
                Item {
                    id: "tag:a.com,2026:3".into(),
                    url: Some("https://a.com/3".into()),
                    ..Item::default()
                },
            ],
            source: Source {
                source: SourceKind::Scrape,
                source_url: "https://a.com/".into(),
            },
        };
        let xml = to_rss(&feed);
        assert!(
            xml.contains(&format!(r#"xmlns:content="{CONTENT_NS}""#)),
            "{xml}"
        );
        assert_eq!(xml.matches("<pubDate>").count(), 1, "undated item has none");
        assert!(
            xml.contains(r#"<guid isPermaLink="false">tag:a.com,2026:3</guid>"#),
            "{xml}"
        );

        let back = parse_feed(
            xml.as_bytes(),
            &Url::parse("https://a.com/rss.xml").unwrap(),
        )
        .unwrap();
        assert_eq!(back.title, "Blog & <Notes>");
        let got: Vec<_> = back
            .items
            .iter()
            .map(|i| {
                (
                    i.id.as_str(),
                    i.url.as_deref(),
                    i.title.as_deref(),
                    i.date_published,
                )
            })
            .collect();
        let want: Vec<_> = feed
            .items
            .iter()
            .map(|i| {
                (
                    i.id.as_str(),
                    i.url.as_deref(),
                    i.title.as_deref(),
                    i.date_published,
                )
            })
            .collect();
        assert_eq!(got, want);
    }
}
