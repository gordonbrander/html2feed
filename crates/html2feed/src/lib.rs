//! Turn any URL into a JSON Feed: the site's own feed if it is one or links to
//! one, else one built from the page's links and the site's sitemap.
//!
//! [`feed_for`] is the one I/O entry point. The steps it is made of
//! ([`classify`], [`parse_feed`], [`discover_feed_links`], [`parse_listing`],
//! [`parse_sitemap`], [`Filter`]) are pure and exported, for callers who bring
//! their own HTTP client or cached bytes.

#![warn(missing_docs)]

mod classify;
mod error;
mod feed;
mod fetch;
mod filter;
mod html;
mod model;
mod rss;
mod sitemap;

pub use self::rss::to_rss;
pub use classify::{Kind, classify};
pub use error::Error;
pub use feed::{from_feed_rs, parse_feed};
pub use fetch::{client, decode_html, get, get_with};
pub use filter::{Filter, canonical_url, glob_match, match_key};
pub use html::{Selectors, discover_feed_links, page_title, parse_listing};
pub use model::{CacheValidators, Feed, Item, JSON_FEED_VERSION, Source, SourceKind};
pub use sitemap::{
    Sitemap, SitemapRef, SitemapUrl, join_key, parse_lastmod, parse_sitemap,
    sitemap_urls_from_robots,
};
pub use url::Url;

use sitemap::Queue;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

/// Options for [`feed_for`].
#[derive(Debug, Clone)]
pub struct Options {
    /// Keep only item URLs matching one of these globs (see [`glob_match`]).
    pub include: Vec<String>,
    /// Drop item URLs matching one of these globs. Wins over `include`.
    pub exclude: Vec<String>,
    /// CSS selectors for scraping an HTML page: which elements are items,
    /// and where their link, title, date and summary are.
    pub selectors: Selectors,
    /// Maximum items returned.
    pub limit: usize,
    /// Item ids to drop (already seen by the caller).
    pub seen: HashSet<String>,
    /// Skip feed discovery on HTML pages.
    pub force_scrape: bool,
    /// Return [`Error::Empty`] when the source has no items, before seen ids
    /// are dropped.
    pub fail_empty: bool,
    /// Validators from the last fetch of this URL ([`Source::cache_validators`]).
    /// Sent on the first request only; a 304 is [`Error::NotModified`].
    pub cache_validators: CacheValidators,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            include: Vec::new(),
            exclude: Vec::new(),
            selectors: Selectors::default(),
            limit: 100,
            seen: HashSet::new(),
            force_scrape: false,
            fail_empty: false,
            cache_validators: CacheValidators::default(),
        }
    }
}

pub(crate) fn normalize_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Fetch `url` and return it as a JSON Feed: the feed itself, the feed it
/// advertises, its scraped links, or its sitemap's URLs.
///
/// The strings beside the feed are warnings: selectors that matched nothing
/// or were ignored, or a source with no items. The feed is still good; print
/// them for whoever chose the selectors. With `fail_empty`, a source with no
/// items is [`Error::Empty`] instead.
pub async fn feed_for(
    client: &reqwest::Client,
    url: &str,
    opts: &Options,
) -> Result<(Feed, Vec<String>), Error> {
    let url = Url::parse(url)
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https"))
        .ok_or_else(|| Error::InvalidUrl(url.to_string()))?;
    opts.selectors.compile()?;
    let mut warnings = Vec::new();
    // A sitemap drops seen ids as it crawls, so it reports whether it found
    // any item itself. The other paths keep seen items until `finish`.
    let mut sitemap_found = false;
    let (final_url, content_type, body, cache_validators) =
        get_with(client, &url, &opts.cache_validators).await?;
    let mut feed = match classify(content_type.as_deref(), &body) {
        // Only a feed's own validators say whether its items changed: a 304
        // on a page says nothing of the feed it links to or the pages it lists.
        Kind::Feed => {
            let mut feed = from_feed(&body, &final_url, opts, SourceKind::Feed)?;
            feed.source.cache_validators = cache_validators;
            feed
        }
        Kind::Sitemap => {
            let (feed, found) = from_sitemap(client, &body, &final_url, opts).await?;
            sitemap_found = found;
            feed
        }
        Kind::Html => {
            let html = decode_html(content_type.as_deref(), &body);
            let links = match opts.force_scrape {
                true => Vec::new(),
                false => discover_feed_links(&html, &final_url),
            };
            match links.first() {
                // Feed wins. If it fails, return that error. `--force-scrape` is the escape hatch.
                Some(link) => {
                    let (feed_url, _, body) = get(client, link).await?;
                    from_feed(&body, &feed_url, opts, SourceKind::Discovered)?
                }
                None => {
                    let (feed, found) = from_scrape(client, &html, &final_url, opts).await?;
                    warnings = found;
                    feed
                }
            }
        }
    };
    if !opts.selectors.is_empty() {
        match feed.source.source {
            SourceKind::Scrape => {}
            SourceKind::Discovered => warnings.push(
                "selectors ignored: the page links to a feed (force_scrape scrapes the page instead)"
                    .into(),
            ),
            SourceKind::Feed | SourceKind::Sitemap => {
                warnings.push("selectors ignored: the URL is a feed or sitemap, not HTML".into())
            }
        }
    }
    if feed.items.is_empty() && !sitemap_found {
        if opts.fail_empty {
            return Err(Error::Empty(warnings));
        }
        warnings.push("feed has no items".into());
    }
    finish(&mut feed.items, opts);
    Ok((feed, warnings))
}

fn from_feed(body: &[u8], url: &Url, opts: &Options, kind: SourceKind) -> Result<Feed, Error> {
    let mut feed = parse_feed(body, url)?;
    feed.source.source = kind;
    if !opts.include.is_empty() || !opts.exclude.is_empty() {
        let filter = Filter::new(&opts.include, &opts.exclude, None);
        feed.items.retain(|i| match &i.url {
            Some(u) => filter.keep_str(u),
            None => opts.include.is_empty(),
        });
    }
    Ok(feed)
}

fn same_host_filter(url: &Url, opts: &Options) -> Filter {
    Filter::new(&opts.include, &opts.exclude, url.host_str())
}

async fn from_scrape(
    client: &reqwest::Client,
    html: &str,
    url: &Url,
    opts: &Options,
) -> Result<(Feed, Vec<String>), Error> {
    let filter = same_host_filter(url, opts);
    let (mut items, warnings) = parse_listing(html, url, &opts.selectors)?;
    items.retain(|i| filter.keep_str(&i.id));
    enrich(client, url, &mut items).await;
    let feed = Feed {
        version: JSON_FEED_VERSION,
        title: page_title(html).unwrap_or_else(|| url.host_str().unwrap_or("").to_string()),
        home_page_url: Some(url.to_string()),
        feed_url: None,
        items,
        source: Source {
            source: SourceKind::Scrape,
            source_url: url.to_string(),
            cache_validators: CacheValidators::default(),
        },
    };
    Ok((feed, warnings))
}

async fn from_sitemap(
    client: &reqwest::Client,
    body: &[u8],
    url: &Url,
    opts: &Options,
) -> Result<(Feed, bool), Error> {
    let filter = same_host_filter(url, opts);
    // The root is already fetched. Mark it visited to end cycles back to it.
    let mut queue = Queue::default();
    queue.mark_visited(url);
    let mut items: Vec<Item> = Vec::new();
    let mut ids = HashSet::new();
    // True once any URL passes the filter, seen or not.
    let mut found = false;
    let mut handle =
        |queue: &mut Queue, items: &mut Vec<Item>, doc_url: &Url, doc: Sitemap| match doc {
            Sitemap::Index(refs) => queue.push_index(doc_url, refs),
            Sitemap::Urls(urls) => {
                for u in urls {
                    let Some(id) = canonical_url(&u.loc, doc_url) else {
                        continue;
                    };
                    if !ids.insert(id.clone()) || !filter.keep_str(&id) {
                        continue;
                    }
                    found = true;
                    if !opts.seen.contains(&id) {
                        items.push(Item {
                            url: Some(id.clone()),
                            id,
                            title: u.title,
                            date_published: u.lastmod,
                            ..Item::default()
                        });
                    }
                }
            }
        };
    handle(
        &mut queue,
        &mut items,
        url,
        sitemap::parse_bytes(body, url)?,
    );
    while !nothing_left_can_win(&queue, &items, opts.limit) {
        for (doc_url, doc) in queue.next_batch(client).await {
            handle(&mut queue, &mut items, &doc_url, doc?);
        }
    }
    let feed = Feed {
        version: JSON_FEED_VERSION,
        title: url.host_str().unwrap_or("").to_string(),
        home_page_url: Some(url.origin().ascii_serialization()),
        feed_url: None,
        items,
        source: Source {
            source: SourceKind::Sitemap,
            source_url: url.to_string(),
            cache_validators: CacheValidators::default(),
        },
    };
    Ok((feed, found))
}

/// True when no unread child sitemap can have an item newer than the `limit`-th newest so far.
fn nothing_left_can_win(queue: &Queue, items: &[Item], limit: usize) -> bool {
    if queue.is_empty() || limit == 0 {
        return true;
    }
    let Some(newest_left) = queue.newest_if_all_dated() else {
        return false;
    };
    let mut dates: Vec<_> = items.iter().filter_map(|i| i.date_published).collect();
    if dates.len() < limit {
        return false;
    }
    let (_, nth, _) = dates.select_nth_unstable_by_key(limit - 1, |d| Reverse(*d));
    *nth > newest_left
}

/// Date scraped items from the site's sitemap. Never fails: any error is skipped.
async fn enrich(client: &reqwest::Client, page: &Url, items: &mut [Item]) {
    // ponytail: enrichment errors are dropped silently. Surface them as warnings if debugging sites gets painful.
    let mut wanted: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, item) in items.iter().enumerate() {
        if item.date_published.is_none()
            && let Ok(u) = Url::parse(&item.id)
        {
            wanted.entry(join_key(&u)).or_default().push(i);
        }
    }
    if wanted.is_empty() {
        return;
    }
    let mut queue = Queue::default();
    let robots = match page.join("/robots.txt") {
        Ok(u) => get(client, &u).await.ok(),
        Err(_) => None,
    };
    let seeds: Vec<Url> = robots
        .map(|(_, _, b)| sitemap_urls_from_robots(&String::from_utf8_lossy(&b)))
        .unwrap_or_default()
        .iter()
        .filter_map(|s| page.join(s).ok())
        .collect();
    let seeds = match seeds.is_empty() {
        true => page.join("/sitemap.xml").into_iter().collect(),
        false => seeds,
    };
    for s in seeds {
        queue.push(s, None);
    }
    while !queue.is_empty() && !wanted.is_empty() {
        for (doc_url, doc) in queue.next_batch(client).await {
            match doc {
                Ok(Sitemap::Index(refs)) => queue.push_index(&doc_url, refs),
                Ok(Sitemap::Urls(urls)) => {
                    for u in urls {
                        let Ok(loc) = doc_url.join(&u.loc) else {
                            continue;
                        };
                        let key = join_key(&loc);
                        let Some(ixs) = wanted.get(&key) else {
                            continue;
                        };
                        for &i in ixs {
                            items[i].title = items[i].title.take().or_else(|| u.title.clone());
                            items[i].date_published = u.lastmod;
                        }
                        if u.lastmod.is_some() {
                            wanted.remove(&key);
                        }
                    }
                }
                Err(_) => {}
            }
        }
    }
}

/// The same last step on every path: sort (dated newest first, then undated
/// in original order), drop seen ids, cut to `limit`.
pub fn finish(items: &mut Vec<Item>, opts: &Options) {
    items.sort_by_key(|i| (i.date_published.is_none(), Reverse(i.date_published)));
    items.retain(|i| !opts.seen.contains(&i.id));
    items.truncate(opts.limit);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, date: Option<&str>) -> Item {
        Item {
            id: id.into(),
            date_published: date.map(|d| d.parse().unwrap()),
            ..Item::default()
        }
    }

    #[test]
    fn finish_sorts_then_drops_seen_then_limits() {
        let mut items = vec![
            item("u1", None),
            item("old", Some("2020-01-01T00:00:00Z")),
            item("u2", None),
            item("new", Some("2026-01-01T00:00:00Z")),
            item("mid", Some("2024-01-01T00:00:00Z")),
        ];
        let opts = Options {
            limit: 3,
            seen: HashSet::from(["new".to_string()]),
            ..Options::default()
        };
        finish(&mut items, &opts);
        let ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["mid", "old", "u1"], "seen applied before limit");
    }
}
