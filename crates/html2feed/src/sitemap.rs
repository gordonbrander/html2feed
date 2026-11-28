use crate::Error;
use crate::fetch::get;
use crate::filter::match_key;
use jiff::Timestamp;
use quick_xml::escape::resolve_predefined_entity;
use quick_xml::events::Event;
use quick_xml::reader::Reader;
use std::cmp::Reverse;
use std::collections::HashSet;
use url::Url;

/// A parsed sitemap.
#[derive(Debug, Clone, PartialEq)]
pub enum Sitemap {
    /// A `<urlset>` of pages.
    Urls(Vec<SitemapUrl>),
    /// A `<sitemapindex>` of child sitemaps.
    Index(Vec<SitemapRef>),
}

/// A page listed in a sitemap.
#[derive(Debug, Clone, PartialEq)]
pub struct SitemapUrl {
    /// The page URL.
    pub loc: String,
    /// When the page last changed.
    pub lastmod: Option<Timestamp>,
    /// The page title, if the sitemap has one.
    pub title: Option<String>,
}

/// A child sitemap listed in a sitemap index.
#[derive(Debug, Clone, PartialEq)]
pub struct SitemapRef {
    /// The child sitemap URL.
    pub loc: String,
    /// When the child sitemap last changed.
    pub lastmod: Option<Timestamp>,
}

/// A W3C datetime with offset, or a bare `YYYY-MM-DD` at 00:00 UTC.
pub fn parse_lastmod(s: &str) -> Option<Timestamp> {
    let s = s.trim();
    s.parse::<Timestamp>().ok().or_else(|| {
        let d: jiff::civil::Date = s.parse().ok()?;
        Some(
            d.to_zoned_datetime(jiff::tz::TimeZone::UTC)
                .ok()?
                .timestamp(),
        )
    })
}

/// Parse a `<urlset>` or `<sitemapindex>`. Namespaces are ignored.
pub fn parse_sitemap(xml: &str) -> Result<Sitemap, Error> {
    parse(xml).map_err(|message| Error::Sitemap {
        url: String::new(),
        message,
    })
}

// Field slots of an `Entry`.
const LOC: usize = 0;
const LASTMOD: usize = 1;
const NEWS_DATE: usize = 2;
const NEWS_TITLE: usize = 3;

/// One `<url>` or `<sitemap>`: the raw text of the first element of each
/// field found inside it, and whether its first `<news:news>` was seen.
#[derive(Default)]
struct Entry {
    fields: [Option<String>; 4],
    news: bool,
}

fn entry_tag(root: &Option<String>) -> &'static str {
    match root.as_deref() {
        Some("sitemapindex") => "sitemap",
        _ => "url",
    }
}

/// Append `s` to the field being captured, if `depth` is its element's.
fn push_text(capture: Option<(usize, usize)>, entries: &mut [Entry], depth: usize, s: &str) {
    if let (Some((d, f)), Some(e)) = (capture, entries.last_mut())
        && d == depth
        && let Some(t) = &mut e.fields[f]
    {
        t.push_str(s);
    }
}

fn parse(xml: &str) -> Result<Sitemap, String> {
    let mut reader = Reader::from_str(xml);
    // Local names of the open elements: [root, entry, ...].
    let mut path: Vec<String> = Vec::new();
    let mut root: Option<String> = None;
    let mut entries: Vec<Entry> = Vec::new();
    let mut in_news = false;
    // (path depth of the element being captured, field slot).
    let mut capture: Option<(usize, usize)> = None;
    loop {
        let ev = reader.read_event().map_err(|e| e.to_string())?;
        match &ev {
            Event::Start(e) | Event::Empty(e) => {
                let name = e.local_name().as_ref().to_string();
                match path.len() {
                    0 if root.is_some() => return Err("more than one root element".into()),
                    0 => root = Some(name.clone()),
                    1 => {
                        if name == entry_tag(&root) {
                            entries.push(Entry::default());
                        }
                    }
                    depth => {
                        let in_entry = path[1] == entry_tag(&root);
                        if let (true, Some(entry)) = (in_entry, entries.last_mut()) {
                            // Only <news:news> children, so <image:title> etc. don't leak in.
                            if depth == 2 && name == "news" && !entry.news {
                                entry.news = true;
                                in_news = true;
                            }
                            let slot = match name.as_str() {
                                "loc" => Some(LOC),
                                "lastmod" => Some(LASTMOD),
                                "publication_date" if in_news => Some(NEWS_DATE),
                                "title" if in_news => Some(NEWS_TITLE),
                                _ => None,
                            };
                            if let Some(f) = slot
                                && capture.is_none()
                                && entry.fields[f].is_none()
                            {
                                entry.fields[f] = Some(String::new());
                                capture = Some((depth + 1, f));
                            }
                        }
                    }
                }
                match ev {
                    Event::Start(_) => path.push(name),
                    _ => capture = None,
                }
            }
            Event::End(_) => {
                path.pop();
                if capture.is_some_and(|(d, _)| d > path.len()) {
                    capture = None;
                }
                if path.len() <= 2 {
                    in_news = false;
                }
            }
            Event::Text(t) => push_text(capture, &mut entries, path.len(), &t.xml10_content()),
            Event::CData(t) => push_text(capture, &mut entries, path.len(), &t.xml10_content()),
            Event::GeneralRef(r) => {
                let resolved = match r.resolve_char_ref().map_err(|e| e.to_string())? {
                    Some(c) => c.to_string(),
                    None => resolve_predefined_entity(r)
                        .ok_or_else(|| format!("unknown entity &{};", &**r))?
                        .to_string(),
                };
                push_text(capture, &mut entries, path.len(), &resolved);
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let Some(root) = root else {
        return Err("no root element".into());
    };
    if !path.is_empty() {
        return Err(format!("unclosed element <{}>", path[path.len() - 1]));
    }
    let text = |s: Option<String>| s.map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
    let entries = entries.into_iter().filter_map(|e| {
        let [loc, lastmod, date, title] = e.fields;
        Some((text(loc)?, text(lastmod), text(date), text(title)))
    });
    if root == "sitemapindex" {
        return Ok(Sitemap::Index(
            entries
                .map(|(loc, lastmod, ..)| SitemapRef {
                    loc,
                    lastmod: lastmod.and_then(|s| parse_lastmod(&s)),
                })
                .collect(),
        ));
    }
    Ok(Sitemap::Urls(
        entries
            .map(|(loc, lastmod, date, title)| SitemapUrl {
                loc,
                lastmod: date
                    .and_then(|s| parse_lastmod(&s))
                    .or_else(|| lastmod.and_then(|s| parse_lastmod(&s))),
                title: title.map(|t| crate::normalize_ws(&t)),
            })
            .collect(),
    ))
}

/// `Sitemap:` lines of a robots.txt.
pub fn sitemap_urls_from_robots(txt: &str) -> Vec<String> {
    txt.lines()
        .filter_map(|l| l.split_once(':'))
        .filter(|(k, _)| k.trim().eq_ignore_ascii_case("sitemap"))
        .map(|(_, v)| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .collect()
}

/// Key for joining scraped items with sitemap entries.
pub fn join_key(url: &Url) -> String {
    match_key(url).trim_end_matches('/').to_string()
}

/// Child sitemaps still to read: newest `lastmod` first, undated last in
/// document order. Every URL ever queued is remembered, so cycles end.
#[derive(Default)]
pub(crate) struct Queue {
    todo: Vec<(Url, Option<Timestamp>)>,
    visited: HashSet<String>,
}

impl Queue {
    pub fn push(&mut self, url: Url, lastmod: Option<Timestamp>) {
        if self.visited.insert(url.to_string()) {
            self.todo.push((url, lastmod));
            // Stable: equal keys (all undated) keep document order.
            self.todo.sort_by_key(|(_, d)| (d.is_none(), Reverse(*d)));
        }
    }

    pub fn mark_visited(&mut self, url: &Url) {
        self.visited.insert(url.to_string());
    }

    pub fn push_index(&mut self, base: &Url, refs: Vec<SitemapRef>) {
        for r in refs {
            if let Ok(u) = base.join(&r.loc) {
                self.push(u, r.lastmod);
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.todo.is_empty()
    }

    /// The newest `lastmod` left, or `None` if any child left is undated.
    pub fn newest_if_all_dated(&self) -> Option<Timestamp> {
        if self.todo.iter().any(|(_, d)| d.is_none()) {
            return None;
        }
        self.todo.first().and_then(|(_, d)| *d)
    }

    /// Fetch and parse the next children, in queue order: 5 concurrently, or
    /// one at a time while every child left is dated, so the stop rule can
    /// cut in before a fetch it would have made pointless.
    pub async fn next_batch(
        &mut self,
        client: &reqwest::Client,
    ) -> Vec<(Url, Result<Sitemap, Error>)> {
        let width = if self.newest_if_all_dated().is_some() {
            1
        } else {
            5
        };
        let n = self.todo.len().min(width);
        let mut set = tokio::task::JoinSet::new();
        for (i, (url, _)) in self.todo.drain(..n).enumerate() {
            let client = client.clone();
            set.spawn(async move {
                let res = fetch_sitemap(&client, &url).await;
                (i, url, res)
            });
        }
        let mut out: Vec<_> = set.join_all().await;
        out.sort_by_key(|(i, ..)| *i);
        out.into_iter().map(|(_, u, r)| (u, r)).collect()
    }
}

pub(crate) async fn fetch_sitemap(client: &reqwest::Client, url: &Url) -> Result<Sitemap, Error> {
    let (_, _, body) = get(client, url).await?;
    parse_bytes(&body, url)
}

pub(crate) fn parse_bytes(body: &[u8], url: &Url) -> Result<Sitemap, Error> {
    parse(&String::from_utf8_lossy(body)).map_err(|message| Error::Sitemap {
        url: url.to_string(),
        message,
    })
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

    fn ts(s: &str) -> Option<Timestamp> {
        Some(s.parse().unwrap())
    }

    #[test]
    fn lastmod() {
        assert_eq!(parse_lastmod("2026-11-10"), ts("2026-11-10T00:00:00Z"));
        assert_eq!(
            parse_lastmod(" 2026-11-12T09:30:00+02:00 "),
            ts("2026-11-12T07:30:00Z")
        );
        assert_eq!(parse_lastmod("yesterday"), None);
    }

    #[test]
    fn urlset() {
        let Sitemap::Urls(urls) = parse_sitemap(&fixture("sitemap.xml")).unwrap() else {
            panic!("expected urlset")
        };
        assert_eq!(urls.len(), 4, "empty loc skipped");
        assert_eq!(urls[0].lastmod, ts("2026-11-10T00:00:00Z"));
        assert_eq!(urls[1].lastmod, ts("2026-11-12T09:30:00Z"));
        assert_eq!(
            urls[2].lastmod,
            ts("2026-11-14T00:00:00Z"),
            "news date wins"
        );
        assert_eq!(urls[2].title.as_deref(), Some("Gamma, the news title"));
        assert_eq!(urls[3].lastmod, None);
    }

    #[test]
    fn index() {
        let Sitemap::Index(refs) = parse_sitemap(&fixture("sitemap-index.xml")).unwrap() else {
            panic!("expected index")
        };
        assert_eq!(refs[0].loc, "/sitemap-old.xml");
        assert_eq!(refs[1].lastmod, ts("2026-11-15T00:00:00Z"));
        assert!(parse_sitemap("<html>").is_err());
    }

    #[test]
    fn entities_and_cdata() {
        let xml = r#"<urlset><url><loc>https://a.com/?a=1&amp;b=&#50;</loc>
            <news><title><![CDATA[A & B]]></title></news></url></urlset>"#;
        let Sitemap::Urls(urls) = parse_sitemap(xml).unwrap() else {
            panic!("expected urlset")
        };
        assert_eq!(urls[0].loc, "https://a.com/?a=1&b=2");
        assert_eq!(urls[0].title.as_deref(), Some("A & B"));
        assert!(parse_sitemap("").is_err());
        assert!(parse_sitemap("<urlset><url></urlset>").is_err());
    }

    #[test]
    fn robots() {
        assert_eq!(
            sitemap_urls_from_robots(&fixture("robots.txt")),
            ["/sitemap.xml.gz"]
        );
        assert_eq!(
            sitemap_urls_from_robots("Sitemap: https://a.com/s.xml\nsitemap:https://a.com/t.xml"),
            ["https://a.com/s.xml", "https://a.com/t.xml"]
        );
    }

    #[test]
    fn queue_order() {
        let base = Url::parse("https://a.com/").unwrap();
        let mut q = Queue::default();
        q.push_index(
            &base,
            vec![
                SitemapRef {
                    loc: "/u1".into(),
                    lastmod: None,
                },
                SitemapRef {
                    loc: "/old".into(),
                    lastmod: ts("2020-01-01T00:00:00Z"),
                },
                SitemapRef {
                    loc: "/u2".into(),
                    lastmod: None,
                },
                SitemapRef {
                    loc: "/new".into(),
                    lastmod: ts("2026-01-01T00:00:00Z"),
                },
                SitemapRef {
                    loc: "/old".into(),
                    lastmod: None,
                },
            ],
        );
        let order: Vec<&str> = q.todo.iter().map(|(u, _)| u.path()).collect();
        assert_eq!(order, ["/new", "/old", "/u1", "/u2"]);
        assert_eq!(q.newest_if_all_dated(), None);
        q.todo.truncate(2);
        assert_eq!(q.newest_if_all_dated(), ts("2026-01-01T00:00:00Z"));
    }
}
