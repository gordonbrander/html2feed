use crate::Error;
use crate::fetch::get;
use crate::filter::match_key;
use jiff::Timestamp;
use std::cmp::Reverse;
use std::collections::HashSet;
use url::Url;

#[derive(Debug, Clone, PartialEq)]
pub enum Sitemap {
    Urls(Vec<SitemapUrl>),
    Index(Vec<SitemapRef>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct SitemapUrl {
    pub loc: String,
    pub lastmod: Option<Timestamp>,
    pub title: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SitemapRef {
    pub loc: String,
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

fn parse(xml: &str) -> Result<Sitemap, String> {
    let doc = roxmltree::Document::parse(xml).map_err(|e| e.to_string())?;
    let root = doc.root_element();
    let child_text = |n: roxmltree::Node, name: &str| {
        n.descendants()
            .find(|c| c.is_element() && c.tag_name().name() == name)
            .and_then(|c| c.text())
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(String::from)
    };
    let entries = |tag: &'static str| {
        root.children()
            .filter(move |n| n.is_element() && n.tag_name().name() == tag)
            .filter_map(move |n| Some((n, child_text(n, "loc")?)))
    };
    if root.tag_name().name() == "sitemapindex" {
        return Ok(Sitemap::Index(
            entries("sitemap")
                .map(|(n, loc)| SitemapRef {
                    loc,
                    lastmod: child_text(n, "lastmod").and_then(|s| parse_lastmod(&s)),
                })
                .collect(),
        ));
    }
    Ok(Sitemap::Urls(
        entries("url")
            .map(|(n, loc)| {
                // Only <news:news> children, so <image:title> etc. don't leak in.
                let news = n
                    .children()
                    .find(|c| c.is_element() && c.tag_name().name() == "news");
                let news_text = |name| news.and_then(|nn| child_text(nn, name));
                SitemapUrl {
                    loc,
                    lastmod: news_text("publication_date")
                        .and_then(|s| parse_lastmod(&s))
                        .or_else(|| child_text(n, "lastmod").and_then(|s| parse_lastmod(&s))),
                    title: news_text("title").map(|t| crate::normalize_ws(&t)),
                }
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
