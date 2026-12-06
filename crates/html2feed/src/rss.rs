use crate::model::Feed;
use jiff::tz::TimeZone;
use quick_xml::escape::escape;

const CONTENT_NS: &str = "http://purl.org/rss/1.0/modules/content/";

/// The feed as an RSS 2.0 document. The `_html2feed` extension is dropped. Use JSON Feed for lossless output.
pub fn to_rss(feed: &Feed) -> String {
    let mut s = format!(
        r#"<?xml version="1.0" encoding="utf-8"?><rss version="2.0" xmlns:content="{CONTENT_NS}"><channel>"#
    );
    let link = feed
        .home_page_url
        .as_deref()
        .unwrap_or(&feed.source.source_url);
    el(&mut s, "title", Some(&feed.title));
    el(&mut s, "link", Some(link));
    el(&mut s, "description", Some(&feed.title));
    for i in &feed.items {
        s.push_str("<item>");
        el(&mut s, "title", i.title.as_deref());
        el(&mut s, "link", i.url.as_deref());
        // isPermaLink defaults to true. Only set it when it is false.
        let attr = match i.url.as_deref() == Some(i.id.as_str()) {
            true => "",
            false => r#" isPermaLink="false""#,
        };
        s.push_str(&format!("<guid{attr}>{}</guid>", escape(&i.id)));
        let date = i.date_published.and_then(|ts| {
            jiff::fmt::rfc2822::to_string(&ts.to_zoned_datetime(TimeZone::UTC)).ok()
        });
        el(&mut s, "pubDate", date.as_deref());
        el(&mut s, "description", i.summary.as_deref());
        el(&mut s, "content:encoded", i.content_html.as_deref());
        s.push_str("</item>");
    }
    s.push_str("</channel></rss>");
    s
}

/// Append `<tag>text</tag>`, escaped, or nothing when there's no text.
fn el(s: &mut String, tag: &str, text: Option<&str>) {
    if let Some(t) = text {
        s.push_str(&format!("<{tag}>{}</{tag}>", escape(t)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{CacheValidators, Item, JSON_FEED_VERSION, Source, SourceKind};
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
                cache_validators: CacheValidators::default(),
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
