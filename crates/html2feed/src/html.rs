use crate::filter::canonical_url;
use crate::model::Item;
use crate::{Error, normalize_ws};
use scraper::{ElementRef, Html, Selector};
use url::Url;

const FEED_TYPES: [&str; 3] = [
    "application/rss+xml",
    "application/atom+xml",
    "application/feed+json",
];
const MAX_TITLE: usize = 200;

fn sel(s: &str) -> Selector {
    Selector::parse(s).expect("static selector")
}

/// Parse a CSS selector, mapping failure to `Error::InvalidSelector`.
pub fn parse_selector(selector: &str) -> Result<Selector, Error> {
    Selector::parse(selector).map_err(|e| Error::InvalidSelector {
        selector: selector.to_string(),
        message: e.to_string(),
    })
}

/// `<base href>` resolved against the page URL, else the page URL.
fn base_url(doc: &Html, page_url: &Url) -> Url {
    doc.select(&sel("base[href]"))
        .next()
        .and_then(|b| page_url.join(b.value().attr("href")?).ok())
        .unwrap_or_else(|| page_url.clone())
}

/// Feeds advertised with `<link rel="alternate">`, best first: the first whose
/// title doesn't mention comments leads, the rest follow in document order.
pub fn discover_feed_links(html: &str, page_url: &Url) -> Vec<Url> {
    let doc = Html::parse_document(html);
    let base = base_url(&doc, page_url);
    let mut found: Vec<(Url, bool)> = doc
        .select(&sel("link[href][rel][type]"))
        .filter(|l| {
            let v = l.value();
            let rel = v.attr("rel").unwrap_or("");
            let ty = v.attr("type").unwrap_or("").split(';').next().unwrap_or("");
            rel.split_whitespace()
                .any(|r| r.eq_ignore_ascii_case("alternate"))
                && FEED_TYPES.contains(&ty.trim().to_ascii_lowercase().as_str())
        })
        .filter_map(|l| {
            let v = l.value();
            let url = base.join(v.attr("href")?.trim()).ok()?;
            let comments = v
                .attr("title")
                .unwrap_or("")
                .to_lowercase()
                .contains("comment");
            Some((url, comments))
        })
        .collect();
    if let Some(i) = found.iter().position(|(_, comments)| !comments) {
        let first = found.remove(i);
        found.insert(0, first);
    }
    found.into_iter().map(|(u, _)| u).collect()
}

fn truncate(s: String) -> String {
    match s.char_indices().nth(MAX_TITLE) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s,
    }
}

/// One item per unique link on the page, or per link matching or inside a `selector` match. Not filtered.
pub fn parse_listing(
    html: &str,
    page_url: &Url,
    selector: Option<&str>,
) -> Result<Vec<Item>, Error> {
    let doc = Html::parse_document(html);
    let base = base_url(&doc, page_url);
    let roots: Vec<ElementRef> = match selector {
        Some(s) => {
            let roots: Vec<_> = doc.select(&parse_selector(s)?).collect();
            if roots.is_empty() {
                return Err(Error::SelectorMatchedNothing(s.to_string()));
            }
            roots
        }
        None => vec![doc.root_element()],
    };
    let own = canonical_url(page_url.as_str(), page_url);
    let a = sel("a[href]");
    let mut items: Vec<Item> = Vec::new();
    let mut titles: Vec<String> = Vec::new();
    let mut index = std::collections::HashMap::new();
    for root in roots {
        // `select` yields descendants only, so add the match itself if it is a link.
        let own_link = a.matches(&root).then_some(root);
        for el in own_link.into_iter().chain(root.select(&a)) {
            let Some(url) = canonical_url(el.value().attr("href").unwrap_or(""), &base) else {
                continue;
            };
            if Some(&url) == own.as_ref() {
                continue;
            }
            let text = normalize_ws(&el.text().collect::<String>());
            let i = *index.entry(url.clone()).or_insert_with(|| {
                items.push(Item {
                    id: url.clone(),
                    url: Some(url),
                    ..Item::default()
                });
                titles.push(String::new());
                items.len() - 1
            });
            if text.chars().count() > titles[i].chars().count() {
                titles[i] = text;
            }
        }
    }
    for (item, title) in items.iter_mut().zip(titles) {
        item.title = (!title.is_empty()).then(|| truncate(title));
    }
    Ok(items)
}

/// The page's `<title>`, whitespace-normalized.
pub fn page_title(html: &str) -> Option<String> {
    let doc = Html::parse_document(html);
    let t = normalize_ws(&doc.select(&sel("title")).next()?.text().collect::<String>());
    (!t.is_empty()).then_some(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> String {
        std::fs::read_to_string(format!(
            "{}/tests/fixtures/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap()
    }

    #[test]
    fn discovery_skips_comments() {
        let page = Url::parse("https://alt.example.com/blog/").unwrap();
        let links = discover_feed_links(&fixture("alternate.html"), &page);
        let links: Vec<&str> = links.iter().map(Url::as_str).collect();
        assert_eq!(
            links,
            [
                "https://alt.example.com/rss.xml",
                "https://alt.example.com/comments.xml"
            ]
        );
        assert!(discover_feed_links(&fixture("listing.html"), &page).is_empty());
    }

    #[test]
    fn discovery_honors_base() {
        let html = r#"<head><base href="https://cdn.example.com/x/"><link rel="alternate" type="application/feed+json" href="feed.json"></head>"#;
        let links = discover_feed_links(html, &Url::parse("https://a.com/").unwrap());
        assert_eq!(links[0].as_str(), "https://cdn.example.com/x/feed.json");
    }

    fn urls(items: &[Item]) -> Vec<&str> {
        items.iter().map(|i| i.id.as_str()).collect()
    }

    #[test]
    fn listing_whole_page() {
        let page = Url::parse("https://example.com/research").unwrap();
        let items = parse_listing(&fixture("listing.html"), &page, None).unwrap();
        assert_eq!(
            urls(&items),
            [
                "https://example.com/",
                "https://example.com/about",
                "https://example.com/research/alpha",
                "https://example.com/research/beta",
                "https://example.com/research/gamma?lang=en",
                "https://other.example.net/x",
                "https://example.com/team/jane",
            ],
            "self link, fragment-only link and mailto skipped; dupes merged"
        );
        assert_eq!(
            items[2].title.as_deref(),
            Some("Alpha: a study"),
            "longest anchor wins"
        );
        assert_eq!(items[2].url.as_deref(), Some(items[2].id.as_str()));
    }

    #[test]
    fn listing_selector() {
        let page = Url::parse("https://example.com/research").unwrap();
        let items = parse_listing(&fixture("listing.html"), &page, Some(".card")).unwrap();
        assert_eq!(items.len(), 3);
        // A selector matching the links themselves gives the same items.
        let links = parse_listing(&fixture("listing.html"), &page, Some(".card a")).unwrap();
        assert_eq!(links, items);
        assert_eq!(links[0].title.as_deref(), Some("Alpha: a study"));
        let err = parse_listing(&fixture("listing.html"), &page, Some(".nope")).unwrap_err();
        assert!(matches!(err, Error::SelectorMatchedNothing(_)));
        let err = parse_listing(&fixture("listing.html"), &page, Some("[[")).unwrap_err();
        assert!(matches!(err, Error::InvalidSelector { .. }));
    }

    #[test]
    fn long_title_truncated() {
        let html = format!(r#"<a href="/x">{}</a>"#, "é".repeat(300));
        let items = parse_listing(&html, &Url::parse("https://a.com/").unwrap(), None).unwrap();
        let t = items[0].title.as_deref().unwrap();
        assert_eq!(t.chars().count(), 201);
        assert!(t.ends_with('…'));
    }

    #[test]
    fn title() {
        assert_eq!(
            page_title(&fixture("listing.html")).as_deref(),
            Some("Research \\ Example")
        );
        assert_eq!(page_title("<title> </title>"), None);
    }
}
