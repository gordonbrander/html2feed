use crate::filter::canonical_url;
use crate::model::Item;
use crate::sitemap::parse_lastmod;
use crate::{Error, normalize_ws};
use scraper::{ElementRef, Html, Selector};
use std::collections::{HashMap, HashSet};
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

/// CSS selectors for scraping a listing page. All optional.
#[derive(Debug, Clone, Default)]
pub struct Selectors {
    /// One match is one item: its link, title, date and summary are searched
    /// inside it. Without it, every link is an item.
    pub item: Option<String>,
    /// Which links are item links: the first match inside each item, or every
    /// match on the page when there is no `item`. Default: any `a[href]`.
    pub link: Option<String>,
    /// The item title, as text. Wins over the link text. Needs `item`.
    pub title: Option<String>,
    /// The publish date: the element's `datetime` attribute, else its text,
    /// as an RFC 3339 timestamp or a `YYYY-MM-DD` date. Needs `item`.
    pub date: Option<String>,
    /// The item summary, as text. Needs `item`.
    pub summary: Option<String>,
}

pub(crate) struct Compiled {
    item: Option<Selector>,
    link: Option<Selector>,
    title: Option<Selector>,
    date: Option<Selector>,
    summary: Option<Selector>,
}

impl Selectors {
    /// True when no selector is set.
    pub fn is_empty(&self) -> bool {
        let Selectors {
            item,
            link,
            title,
            date,
            summary,
        } = self;
        [item, link, title, date, summary]
            .iter()
            .all(|s| s.is_none())
    }

    /// Parse every selector, failing on the first invalid one.
    pub(crate) fn compile(&self) -> Result<Compiled, Error> {
        let one = |s: &Option<String>| s.as_deref().map(parse_selector).transpose();
        Ok(Compiled {
            item: one(&self.item)?,
            link: one(&self.link)?,
            title: one(&self.title)?,
            date: one(&self.date)?,
            summary: one(&self.summary)?,
        })
    }
}

fn text_of(el: ElementRef) -> String {
    normalize_ws(&el.text().collect::<String>())
}

/// The items scraped from a listing page, and warnings about selectors that
/// had no effect. Not filtered.
///
/// With no `item` selector, one item per unique link matching `link`, titled
/// by its longest link text. With one, one item per match: see [`Selectors`].
// ponytail: warnings are strings. Make them an enum if a caller needs to match on them.
pub fn parse_listing(
    html: &str,
    page_url: &Url,
    selectors: &Selectors,
) -> Result<(Vec<Item>, Vec<String>), Error> {
    let c = selectors.compile()?;
    let doc = Html::parse_document(html);
    let base = base_url(&doc, page_url);
    let own = canonical_url(page_url.as_str(), page_url);
    let a = sel("a[href]");
    let link_sel = c.link.as_ref().unwrap_or(&a);
    // (url, text) of each usable item link at or under `root`, in document order.
    let links = |root: ElementRef| -> Vec<(String, String)> {
        // `select` yields descendants only, so add the root itself if it matches.
        let own_link = link_sel.matches(&root).then_some(root);
        own_link
            .into_iter()
            .chain(root.select(link_sel))
            .filter(|el| a.matches(el))
            .filter_map(|el| {
                let url = canonical_url(el.value().attr("href")?, &base)?;
                (Some(&url) != own.as_ref()).then(|| (url, text_of(el)))
            })
            .collect()
    };
    let fields = [
        ("title", &selectors.title),
        ("date", &selectors.date),
        ("summary", &selectors.summary),
    ];
    let mut warnings = Vec::new();
    let mut items: Vec<Item> = Vec::new();

    let Some(item_sel) = &c.item else {
        for (name, s) in fields {
            if s.is_some() {
                warnings.push(format!(
                    "{name} selector ignored: it needs an item selector"
                ));
            }
        }
        let found = links(doc.root_element());
        if found.is_empty()
            && let Some(s) = &selectors.link
        {
            warnings.push(format!("link selector {s:?} matched no links on the page"));
        }
        let mut index = HashMap::new();
        for (url, text) in found {
            let i = *index.entry(url.clone()).or_insert_with(|| {
                items.push(Item {
                    id: url.clone(),
                    url: Some(url),
                    ..Item::default()
                });
                items.len() - 1
            });
            // Longest link text wins: a card's "Read more" loses to its headline.
            let title = &mut items[i].title;
            if text.chars().count() > title.as_deref().map_or(0, |t| t.chars().count()) {
                *title = Some(text);
            }
        }
        for item in &mut items {
            item.title = item.title.take().map(truncate);
        }
        return Ok((items, warnings));
    };

    let roots: Vec<ElementRef> = doc.select(item_sel).collect();
    if roots.is_empty() {
        let s = selectors.item.as_deref().unwrap_or_default();
        warnings.push(format!("item selector {s:?} matched nothing on the page"));
        return Ok((items, warnings));
    }
    let total = roots.len();
    let mut linkless = 0;
    let mut matched = [false; 3];
    let mut date_parsed = false;
    let mut bad_date: Option<String> = None;
    let mut seen = HashSet::new();
    for root in roots {
        let found = links(root);
        let Some((url, _)) = found.first().cloned() else {
            linkless += 1;
            continue;
        };
        // The longest text among this item's links to the same URL, so an
        // image link ahead of the headline link doesn't leave the title empty.
        let link_text = found
            .into_iter()
            .filter(|(u, _)| *u == url)
            .map(|(_, t)| t)
            .max_by_key(|t| t.chars().count());
        let field = |s: &Option<Selector>| s.as_ref().and_then(|s| root.select(s).next());
        let els = [field(&c.title), field(&c.date), field(&c.summary)];
        for (hit, el) in matched.iter_mut().zip(els) {
            *hit |= el.is_some();
        }
        let text = |el: Option<ElementRef>| el.map(text_of).filter(|t| !t.is_empty());
        let date = els[1].and_then(|el| {
            let raw = match el.value().attr("datetime") {
                Some(d) => d.trim().to_string(),
                None => text_of(el),
            };
            let date = parse_lastmod(&raw);
            if date.is_none() {
                bad_date.get_or_insert(raw);
            }
            date
        });
        date_parsed |= date.is_some();
        // Two items with one URL: the first wins.
        if !seen.insert(url.clone()) {
            continue;
        }
        items.push(Item {
            id: url.clone(),
            url: Some(url),
            title: text(els[0])
                .or(link_text.filter(|t| !t.is_empty()))
                .map(truncate),
            date_published: date,
            summary: text(els[2]),
            ..Item::default()
        });
    }
    if linkless > 0 {
        warnings.push(format!(
            "{linkless} of {total} item selector matches had no link and were skipped"
        ));
    }
    // No item was read, so the field selectors below were never tried.
    if items.is_empty() {
        return Ok((items, warnings));
    }
    for ((name, s), hit) in fields.into_iter().zip(matched) {
        if let Some(s) = s
            && !hit
        {
            warnings.push(format!(
                "{name} selector {s:?} matched nothing inside any item"
            ));
        }
    }
    if let (Some(s), Some(raw), false) = (&selectors.date, bad_date, date_parsed) {
        warnings.push(format!(
            "date selector {s:?} matched, but no value parsed as a date (first: {raw:?}); expected RFC 3339 or YYYY-MM-DD"
        ));
    }
    Ok((items, warnings))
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

    fn page() -> Url {
        Url::parse("https://example.com/research").unwrap()
    }

    fn sels(item: Option<&str>, link: Option<&str>) -> Selectors {
        Selectors {
            item: item.map(String::from),
            link: link.map(String::from),
            ..Selectors::default()
        }
    }

    #[test]
    fn listing_whole_page() {
        let (items, warnings) =
            parse_listing(&fixture("listing.html"), &page(), &Selectors::default()).unwrap();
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
        assert!(warnings.is_empty());
    }

    #[test]
    fn listing_link_selector() {
        let html = fixture("listing.html");
        let (items, _) = parse_listing(&html, &page(), &sels(None, Some(".card a"))).unwrap();
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].title.as_deref(), Some("Alpha: a study"));
        // Matches that are not links are ignored, so this finds nothing.
        let (items, warnings) = parse_listing(&html, &page(), &sels(None, Some(".card"))).unwrap();
        assert!(items.is_empty());
        assert_eq!(
            warnings,
            [r#"link selector ".card" matched no links on the page"#]
        );
        let err = parse_listing(&html, &page(), &sels(None, Some("[["))).unwrap_err();
        assert!(matches!(err, Error::InvalidSelector { .. }));
    }

    #[test]
    fn listing_items() {
        let html = fixture("listing.html");
        let (items, warnings) = parse_listing(&html, &page(), &sels(Some(".card"), None)).unwrap();
        assert_eq!(
            urls(&items),
            [
                "https://example.com/research/alpha",
                "https://example.com/research/beta",
                "https://example.com/research/gamma?lang=en",
            ]
        );
        assert_eq!(items[0].title.as_deref(), Some("Alpha: a study"));
        assert!(warnings.is_empty());

        // One item per match, however many links it holds: the first usable one.
        let (items, _) = parse_listing(&html, &page(), &sels(Some("nav"), None)).unwrap();
        assert_eq!(urls(&items), ["https://example.com/"]);
        let sel = sels(Some("nav"), Some("a[href='/about']"));
        let (items, _) = parse_listing(&html, &page(), &sel).unwrap();
        assert_eq!(urls(&items), ["https://example.com/about"]);

        // Selectors that find no item give no items and say why.
        let (items, warnings) = parse_listing(&html, &page(), &sels(Some(".nope"), None)).unwrap();
        assert!(items.is_empty());
        assert_eq!(
            warnings,
            [r#"item selector ".nope" matched nothing on the page"#]
        );
        // No item was read, so the title selector gets no warning of its own.
        let sel = Selectors {
            title: Some("h2".into()),
            ..sels(Some(".card"), Some(".nope"))
        };
        let (items, warnings) = parse_listing(&html, &page(), &sel).unwrap();
        assert!(items.is_empty());
        assert_eq!(
            warnings,
            ["3 of 3 item selector matches had no link and were skipped"]
        );
    }

    #[test]
    fn item_fields() {
        let html = r#"
            <article><a href="/tag/x">x</a><a class="t" href="/a">Read</a><h2>Alpha</h2>
              <time datetime="2026-11-20">Nov 20</time><p>About <em>alpha</em>.</p></article>
            <article><a href="/b"><img></a><a href="/b">Beta link</a><time>2026-11-21T10:00:00Z</time></article>
            <a class="card" href="/c"><h2>Gamma</h2><time>last week</time></a>
            <article>No link here</article>
            <article><a href="/a">Alpha again</a></article>"#;
        let sel = Selectors {
            item: Some("article, .card".into()),
            link: Some("a:not([href^='/tag/'])".into()),
            title: Some("h2".into()),
            date: Some("time".into()),
            summary: Some("p".into()),
        };
        let (items, warnings) = parse_listing(html, &page(), &sel).unwrap();
        assert_eq!(
            urls(&items),
            [
                "https://example.com/a",
                "https://example.com/b",
                "https://example.com/c"
            ],
            "link selector skips the tag link; the element itself can be the link; same URL merges"
        );
        assert_eq!(
            items[0].title.as_deref(),
            Some("Alpha"),
            "title selector wins"
        );
        assert_eq!(items[0].summary.as_deref(), Some("About alpha."));
        assert_eq!(
            items[0].date_published,
            Some("2026-11-20T00:00:00Z".parse().unwrap())
        );
        assert_eq!(
            items[1].title.as_deref(),
            Some("Beta link"),
            "no title match: longest text among links to the item URL"
        );
        assert_eq!(
            items[1].date_published,
            Some("2026-11-21T10:00:00Z".parse().unwrap()),
            "no datetime attribute: text"
        );
        assert_eq!(items[1].summary, None);
        assert_eq!(items[2].title.as_deref(), Some("Gamma"));
        assert_eq!(items[2].date_published, None, "unparseable date dropped");
        assert_eq!(
            warnings,
            ["1 of 5 item selector matches had no link and were skipped"]
        );
    }

    #[test]
    fn selector_warnings() {
        let html = r#"<article><a href="/a">A</a><time>Nov 20, 2026</time></article>"#;
        let sel = Selectors {
            item: Some("article".into()),
            title: Some("h2".into()),
            date: Some("time".into()),
            ..Selectors::default()
        };
        let (items, warnings) = parse_listing(html, &page(), &sel).unwrap();
        assert_eq!(items[0].title.as_deref(), Some("A"));
        assert_eq!(
            warnings,
            [
                r#"title selector "h2" matched nothing inside any item"#,
                r#"date selector "time" matched, but no value parsed as a date (first: "Nov 20, 2026"); expected RFC 3339 or YYYY-MM-DD"#,
            ]
        );
        // Field selectors do nothing without an item to search inside.
        let sel = Selectors { item: None, ..sel };
        let (items, warnings) = parse_listing(html, &page(), &sel).unwrap();
        assert_eq!(items[0].date_published, None);
        assert_eq!(
            warnings,
            [
                "title selector ignored: it needs an item selector",
                "date selector ignored: it needs an item selector",
            ]
        );
    }

    #[test]
    fn long_title_truncated() {
        let html = format!(r#"<a href="/x">{}</a>"#, "é".repeat(300));
        let page = Url::parse("https://a.com/").unwrap();
        let (items, _) = parse_listing(&html, &page, &Selectors::default()).unwrap();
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
