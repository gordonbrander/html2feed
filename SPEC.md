# html2feed — SPEC

How to build what [`PRD.md`](./PRD.md) describes. **Read `PRD.md` (next to this file, at the repo root) before starting**: it has the user stories, goals, non-goals and the numbered must/should/could requirements this spec implements. When the two disagree, the PRD's requirements win: fix this file to match, then build.

## Layout

```
Cargo.toml                    # workspace
crates/html2feed/             # lib
  src/lib.rs                  # Options, feed_for, re-exports
  src/model.rs                # Feed, Item, Source (serde → JSON Feed 1.1)
  src/error.rs                # Error
  src/fetch.rs                # client(), get(), get_with()
  src/classify.rs             # Kind, classify()
  src/feed.rs                 # parse_feed() via feed-rs, from_feed_rs()
  src/html.rs                 # discover_feed_links(), parse_listing(), page_title()
  src/sitemap.rs              # parse_sitemap(), sitemap_urls_from_robots(), parse_lastmod()
  src/filter.rs               # glob_match(), match_key(), canonical_url(), Filter
  tests/fixtures/…            # see Testing
  tests/feed_for.rs           # end-to-end against wiremock
crates/html2feed-cli/
  src/main.rs                 # clap → Options → feed_for → stdout
```

Rust edition 2024, stable toolchain. No other crates, no feature flags of our own.

Two crates in one workspace, so library users never compile CLI dependencies and the two version independently (the `typos` / `typos-cli` pattern):

```toml
# Cargo.toml
[workspace]
resolver = "3"
members = ["crates/html2feed", "crates/html2feed-cli"]

# crates/html2feed-cli/Cargo.toml
[package]
name = "html2feed-cli"
[[bin]]
name = "html2feed"          # `cargo install html2feed-cli` installs `html2feed`
path = "src/main.rs"
[dependencies]
html2feed = { path = "../html2feed", version = "0.1" }
```

Shared versions go in `[workspace.dependencies]`; each crate uses `dep = { workspace = true }`.

## Dependencies

`crates/html2feed`:

| crate | version | use |
|---|---|---|
| feed-rs | 3.1 | parse RSS 0.x/1/2, Atom, JSON Feed — the only feed parser |
| reqwest | 0.13, features `gzip`, `brotli`, `deflate` (defaults kept: rustls) | HTTP |
| scraper | 0.29 | HTML + CSS selectors |
| roxmltree | 0.21 | sitemaps |
| url | 2.5 | resolution, canonicalization |
| jiff | whatever version feed-rs depends on (`cargo tree -i jiff`), feature `serde` | dates |
| serde (derive), serde_json | 1 | output |
| tokio | 1, features `rt`, `sync` | `JoinSet` for sitemap fan-out |
| thiserror | 2 | `Error` |
| flate2 | 1.1 | `.xml.gz` sitemaps |
| encoding_rs | 0.8 | decode HTML by charset |

dev: `wiremock` 0.6, `tokio` (`macros`, `rt-multi-thread`).

`crates/html2feed-cli`: `html2feed` (path), `clap` 4.6 (`derive`), `tokio` (`macros`, `rt-multi-thread`), `serde_json`.

## Public API

```rust
pub struct Options {
    pub include: Vec<String>,        // glob patterns, see Filtering
    pub exclude: Vec<String>,
    pub selectors: Selectors,        // CSS; scrape only
    pub limit: usize,                // default 100
    pub seen: HashSet<String>,       // item ids to drop
    pub force_scrape: bool,          // skip feed discovery on HTML pages
    pub fail_empty: bool,            // a source with no items is Error::Empty
    pub cache_validators: CacheValidators, // from the last fetch; a 304 is Error::NotModified
}
impl Default for Options { /* limit: 100, rest empty */ }

/// A reqwest client with browser headers, 30s timeout, default redirect policy (10).
pub fn client() -> reqwest::Client;

/// The one I/O entry point.
pub async fn feed_for(client: &reqwest::Client, url: &str, opts: &Options) -> Result<(Feed, Vec<String>), Error>; // feed + warnings

// Pure, re-exported so callers with their own HTTP or cached bytes can use them:
pub fn classify(content_type: Option<&str>, body: &[u8]) -> Kind;
pub fn parse_feed(body: &[u8], url: &Url) -> Result<Feed, Error>;
pub fn discover_feed_links(html: &str, page_url: &Url) -> Vec<Url>;
pub struct Selectors { pub item: Option<String>, pub link: Option<String>, pub title: Option<String>, pub date: Option<String>, pub summary: Option<String> }
pub fn parse_listing(html: &str, page_url: &Url, selectors: &Selectors) -> Result<(Vec<Item>, Vec<String>), Error>; // items + warnings
pub fn parse_sitemap(xml: &str) -> Result<Sitemap, Error>;
pub fn glob_match(pattern: &str, text: &str) -> bool;
```

The client is passed in, not built inside `feed_for`: callers configure proxies, timeouts or reuse one across calls; tests point it at wiremock.

## Model and output

```rust
#[derive(Serialize)]
pub struct Feed {
    pub version: &'static str,          // "https://jsonfeed.org/version/1.1"
    pub title: String,                  // required by JSON Feed
    #[serde(skip_serializing_if = "Option::is_none")] pub home_page_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")] pub feed_url: Option<String>,
    pub items: Vec<Item>,
    #[serde(rename = "_html2feed")] pub source: Source,
}

#[derive(Serialize)]
pub struct Item {
    pub id: String,
    // all below: skip_serializing_if none
    pub url: Option<String>,
    pub title: Option<String>,
    pub date_published: Option<jiff::Timestamp>,   // serializes RFC 3339
    pub summary: Option<String>,
    pub content_html: Option<String>,
}

#[derive(Serialize)]
pub struct Source {
    pub source: SourceKind,     // "feed" | "discovered" | "scrape" | "sitemap" (serde rename_all lowercase)
    pub source_url: String,     // the URL whose body produced the items
    #[serde(skip_serializing_if = "CacheValidators::is_empty")]
    pub cache_validators: CacheValidators, // only when the URL itself was a feed
}

#[derive(Default, Serialize)]
pub struct CacheValidators {
    pub etag: Option<String>,          // ETag, sent back as If-None-Match
    pub last_modified: Option<String>, // Last-Modified, sent back as If-Modified-Since
}
```

JSON Feed allows `_`-prefixed top-level extensions; readers ignore them. Atom later = another serializer over `Feed`; nothing else changes.

Example (`html2feed https://www.anthropic.com/research -i 'https://anthropic.com/research/*'`):

```json
{"version":"https://jsonfeed.org/version/1.1","title":"Research \\ Anthropic","home_page_url":"https://www.anthropic.com/research","items":[{"id":"https://www.anthropic.com/research/foo","url":"https://www.anthropic.com/research/foo","title":"Foo","date_published":"2026-11-20T00:00:00Z"}],"_html2feed":{"source":"scrape","source_url":"https://www.anthropic.com/research"}}
```

## Errors

```rust
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid URL {0:?}")]                         InvalidUrl(String),
    #[error("fetching {url}: {source}")]                  Http { url: String, source: reqwest::Error },
    #[error("fetching {url}: HTTP {status}")]             Status { url: String, status: u16 },
    #[error("fetching {url}: body over 20 MiB")]          TooLarge { url: String },
    #[error("parsing feed {url}: {source}")]              Feed { url: String, source: feed_rs::parser::ParseFeedError },
    #[error("parsing sitemap {url}: {message}")]          Sitemap { url: String, message: String },
    #[error("invalid CSS selector {selector:?}: {message}")] InvalidSelector { selector: String, message: String },
    #[error("feed has no items")]                         Empty(Vec<String>), // only with fail_empty; holds the warnings so far
    #[error("{url} not modified")]                        NotModified { url: String }, // only with cache_validators: the server answered 304
}
```

An empty `items` is success unless `fail_empty` is set. Every other message names the URL involved, so an agent can act on it.

## Algorithm

`feed_for(client, url, opts)`:

1. Parse `url` (`Url::parse`; only `http`/`https`, else `InvalidUrl`). Validate every selector in `opts.selectors` up front with `scraper::Selector::parse` (`InvalidSelector`), so a bad selector fails even if a feed is found.
2. `get_with(url, opts.cache_validators)` → `(final_url, content_type, bytes, cache_validators)`. `final_url` (after redirects) is the base for everything that follows. A 304 is `NotModified`. Only this first request is conditional, and the validators it returns are kept in `Source::cache_validators` only on the `Feed` path: a page's validators say nothing about the feed it links to or the pages and sitemaps it leads to.
3. `classify(content_type, bytes)`:
   - `Html` → step 4. `Sitemap` → step 6. `Feed` → step 5 with `SourceKind::Feed`.
4. **HTML.** Decode (see Fetching).
   - Unless `force_scrape`: `discover_feed_links`. If non-empty, `get` the chosen link and go to step 5 with `SourceKind::Discovered`. If fetching or parsing that feed fails, return the error (do not silently fall back to scraping — feed wins; `--force-scrape` is the escape hatch).
   - Else **scrape**: `parse_listing(html, final_url, selectors)` → filter (with same-host default) → enrich from sitemap (step 7) → `SourceKind::Scrape`. Title = `page_title(html)` or the host.
5. **Feed.** `parse_feed(bytes, feed_url)`. If `include` or `exclude` is non-empty, apply them to items by `url` (no same-host default; an item with no `url` is dropped when `include` is non-empty, kept otherwise).
6. **Sitemap.** Read the tree, stopping early when `limit` allows (see Sitemaps) → items → filter (with same-host default). Title = host, `home_page_url` = origin.
7. **Enrich** (scrape only, never fatal): find sitemaps (robots.txt `Sitemap:` lines on the origin, else `{origin}/sitemap.xml`), read them breadth-first, and for each scraped item with no date, set `date_published` from the matching sitemap entry (by `join_key`), and `title` from `news:title` if the item has none. Stop fetching as soon as every item is dated. Any error in this step is ignored.
8. **Empty check**, the same on every path, after filtering and before `seen` ids are dropped: if the source has no items, return `Error::Empty(warnings)` when `fail_empty` is set, else add the warning `feed has no items`. A sitemap drops seen ids as it crawls, so it counts as empty only if no URL passed the filter, seen or not. All items seen is not empty.
9. **Finish**, the same on every path, in this order: sort → drop `seen` ids → truncate to `limit`.
   - Sort: stable sort by key `(date.is_none(), Reverse(date))` — dated items newest first, then undated in document/feed order.
   - Seen before limit, so the caller gets up to N *new* items.

### Classification

`classify(content_type, body)`, first match wins:
1. Content-Type mime is `text/html` or `application/xhtml+xml` → `Html`.
2. (gzip is already undone by `get`.) Skip a UTF-8 BOM and leading whitespace. Look at the first 4 KiB, lowercased:
   - contains `<urlset` or `<sitemapindex` → `Sitemap`
   - starts with `<!doctype html` or contains `<html` before any `<rss`/`<feed`/`<rdf` → `Html`
3. Else `Feed` (feed-rs decides; if it rejects, that's `Error::Feed`).

### Feed parsing (feed-rs)

```rust
let parser = feed_rs::parser::Builder::new()
    .base_uri(Some(url.as_str()))
    .id_generator(|links, title, uri| match links.first() {
        Some(l) => canonical_url(&l.href, uri).unwrap_or_else(|| l.href.clone()),
        None => feed_rs::parser::generate_id(links, title, uri),
    })
    .build();
let f = parser.parse(body)?;     // bytes, not text: feed-rs honors the XML prolog encoding
```

`from_feed_rs` mapping:
- `title` ← `f.title.content` trimmed, else host of `url`.
- `home_page_url` ← first link with `rel` `None` or `"alternate"`, else first link.
- `feed_url` ← `url` (the fetched feed URL).
- each entry → `Item`:
  - `id` ← `entry.id`
  - `url` ← first link with `rel` `None`/`"alternate"`, else first link
  - `title` ← `entry.title.content`, whitespace-normalized; `None` if empty
  - `date_published` ← `entry.published.or(entry.updated)` → `Timestamp`
  - `summary` ← `entry.summary.content` trimmed; `content_html` ← `entry.content.body`

No `feed_rs` type appears in our public API except inside `Error::Feed`.

### Discovery

`discover_feed_links(html, page_url)`:
- Base = `<base href>` resolved against `page_url` if present, else `page_url`.
- Collect `link[href]` whose `rel` attribute, split on whitespace, contains `alternate` (case-insensitive), and whose `type` (lowercased, params stripped) is `application/rss+xml`, `application/atom+xml` or `application/feed+json`. Resolve `href`; drop failures. Document order.
- Choice: the first whose `title` does not contain `comment` (case-insensitive); else the first.

### Listing scrape

`parse_listing(html, page_url, selectors)` returns the items and a list of warnings. A link is an `a[href]` matching `selectors.link` (default: any `a[href]`) whose `canonical_url(href, base)` is `Some` and is not the page's own canonical URL. `id` = `url` = canonical URL. Filtering is applied by the caller, not here.

Without `selectors.item` (link mode, a port of eto `apps/api/features/feeds/html.ts` `parseListing`):
- Every link on the page, in document order, deduped by canonical URL, keeping the first position.
- Title = the longest whitespace-normalized anchor text among an URL's anchors (a card's "Read more" loses to its headline), truncated to 200 chars on a char boundary with `…`; `None` if empty.
- `selectors.link` given and no link found → no items, and a warning naming the selector.

With `selectors.item` (item mode): each matching element is one item.
- Zero matches → no items, and a warning naming the selector.
- URL = the first link at or under the element (the element itself counts if it is a link). No link → the element is skipped. No element has a link → no items, and only the skipped-elements warning below.
- Title = text of the first `selectors.title` match in the element, else the longest text among the element's links to the item URL; truncated as above.
- Date = first `selectors.date` match: its `datetime` attribute, else its text, through `parse_lastmod`; unparseable → `None`.
- Summary = text of the first `selectors.summary` match; no cap.
- Two elements with the same URL: the first wins.

Warnings (plain strings; the feed is still good):
- an item or link selector that matched nothing.
- item mode: N of M elements skipped for having no link; a title / date / summary selector that matched in no element; a date selector that matched but never parsed (quotes the first value).
- link mode: a title / date / summary selector was given (it needs `selectors.item`).
- `feed_for` adds one when any selector is set but the items came from a feed or sitemap, and one when the source has no items (see Algorithm step 8).

Any selector that fails to parse → `InvalidSelector` (also checked up front in `feed_for`).

`page_title(html)` or the host.
5. **Feed.** `parse_feed(bytes, feed_url)`. If `include` or `exclude` is non-empty, apply them to items by `url` (no same-host default; an item with no `url` is dropped when `include` is non-empty, kept otherwise).
6. **Sitemap.** Read the tree, stopping early when `limit` allows (see Sitemaps) → items → filter (with same-host default). Title = host, `home_page_url` = origin.
7. **Enrich** (scrape only, never fatal): find sitemaps (robots.txt `Sitemap:` lines on the origin, else `{origin}/sitemap.xml`), read them breadth-first, and for each scraped item with no date, set `date_published` from the matching sitemap entry (by `join_key`), and `title` from `news:title` if the item has none. Stop fetching as soon as every item is dated. Any error in this step is ignored.
8. **Finish**, the same on every path, in this order: sort → drop `seen` ids → truncate to `limit`.
   - Sort: stable sort by key `(date.is_none(), Reverse(date))` — dated items newest first, then undated in document/feed order.
   - Seen before limit, so the caller gets up to N *new* items.

### Classification

`classify(content_type, body)`, first match wins:
1. Content-Type mime is `text/html` or `application/xhtml+xml` → `Html`.
2. (gzip is already undone by `get`.) Skip a UTF-8 BOM and leading whitespace. Look at the first 4 KiB, lowercased:
   - contains `<urlset` or `<sitemapindex` → `Sitemap`
   - starts with `<!doctype html` or contains `<html` before any `<rss`/`<feed`/`<rdf` → `Html`
3. Else `Feed` (feed-rs decides; if it rejects, that's `Error::Feed`).

### Feed parsing (feed-rs)

```rust
let parser = feed_rs::parser::Builder::new()
    .base_uri(Some(url.as_str()))
    .id_generator(|links, title, uri| match links.first() {
        Some(l) => canonical_url(&l.href, uri).unwrap_or_else(|| l.href.clone()),
        None => feed_rs::parser::generate_id(links, title, uri),
    })
    .build();
let f = parser.parse(body)?;     // bytes, not text: feed-rs honors the XML prolog encoding
```

`from_feed_rs` mapping:
- `title` ← `f.title.content` trimmed, else host of `url`.
- `home_page_url` ← first link with `rel` `None` or `"alternate"`, else first link.
- `feed_url` ← `url` (the fetched feed URL).
- each entry → `Item`:
  - `id` ← `entry.id`
  - `url` ← first link with `rel` `None`/`"alternate"`, else first link
  - `title` ← `entry.title.content`, whitespace-normalized; `None` if empty
  - `date_published` ← `entry.published.or(entry.updated)` → `Timestamp`
  - `summary` ← `entry.summary.content` trimmed; `content_html` ← `entry.content.body`

No `feed_rs` type appears in our public API except inside `Error::Feed`.

### Discovery

`discover_feed_links(html, page_url)`:
- Base = `<base href>` resolved against `page_url` if present, else `page_url`.
- Collect `link[href]` whose `rel` attribute, split on whitespace, contains `alternate` (case-insensitive), and whose `type` (lowercased, params stripped) is `application/rss+xml`, `application/atom+xml` or `application/feed+json`. Resolve `href`; drop failures. Document order.
- Choice: the first whose `title` does not contain `comment` (case-insensitive); else the first.

### Listing scrape

`parse_listing(html, page_url, selector)` — port of eto `apps/api/features/feeds/html.ts` `parseListing`:
- Roots: elements matching `selector`, or the document. Selector given and zero matches → `SelectorMatchedNothing`. A root that is itself an `a[href]` counts as a link, along with the links inside it.
- Every `a[href]` under the roots, in document order. `canonical_url(href, base)`; skip `None`, skip the page's own canonical URL.
- Dedupe by canonical URL, keeping the first position. Title = the longest whitespace-normalized anchor text among an URL's anchors (a card's "Read more" loses to its headline), truncated to 200 chars on a char boundary with `…`; `None` if empty.
- `id` = `url` = canonical URL. Filtering is applied by the caller, not here.

`parse_listing_with(…, fields)` is the same, plus item fields. Each root is a scope: the first element under it matching `fields.title` / `date` / `summary` fills that field for every link in the root. Title and summary are whitespace-normalized text; the title wins over anchor text. Date is the `datetime` attribute, else the text, through `parse_lastmod`; unparseable → `None`. No match in a root leaves the field alone. A link in several roots keeps the first value. Invalid field selector → `InvalidSelector` (also checked up front in `feed_for`).

`page_title(html)`: `<title>` text, whitespace-normalized; `None` if empty.

### Filtering

`canonical_url(href, base) -> Option<String>`: resolve with `Url::join`; only `http`/`https`; drop the fragment; keep the query. This string is the item id.

`match_key(url)`: origin + path (no query, no fragment), with a leading `www.` removed from the host. Patterns are matched against it, after removing `www.` from the pattern too.

`glob_match(pattern, text)`: anchored at both ends.
- `**` matches any run of characters, including `/`, possibly empty.
- `*` matches any run of characters except `/`, possibly empty.
- Everything else is literal. No `?`, no classes, no escaping.
- Implementation: tokenize into `Lit(&str) | Star | DoubleStar`, then a recursive matcher over (token index, text index). Patterns are short; plain recursion is fine.
  `// ponytail: exponential on pathological patterns like **a**a**a; memoize on (token, pos) if that ever shows up.`

`Filter { include, exclude, same_host: Option<String> }::keep(url)`:
1. any `exclude` matches → false
2. `include` non-empty → any `include` matches
3. `same_host` set → host of `url` equals it, `www.` ignored on both sides
4. else true

Required cases (unit tests):

| pattern | text | match |
|---|---|---|
| `https://a.com/blog/*` | `https://a.com/blog/post` | yes |
| `https://a.com/blog/*` | `https://a.com/blog/2024/post` | no |
| `https://a.com/blog/**` | `https://a.com/blog/2024/post` | yes |
| `https://a.com/*/research/**` | `https://a.com/en/research/x/y` | yes |
| `https://a.com/*/research/**` | `https://a.com/en/us/research/x` | no |
| `https://a.com/blog` | `https://a.com/blog` | yes |
| `https://a.com/blog` | `https://a.com/blog/` | no |
| `https://a.com/blog/*` | `https://a.com/blog/` | yes (empty segment) |
| `https://www.a.com/x/*` (via Filter) | `https://a.com/x/y` | yes |

### Sitemaps

`parse_sitemap(xml) -> Result<Sitemap>`; `enum Sitemap { Urls(Vec<SitemapUrl>), Index(Vec<SitemapRef>) }`; `SitemapUrl { loc, lastmod: Option<Timestamp>, title: Option<String> }`; `SitemapRef { loc, lastmod: Option<Timestamp> }`.
- Match elements by local name (ignore namespaces): root `sitemapindex` → `Index` of each `sitemap`'s `loc` and `lastmod`; otherwise `Urls` from each `url`: `loc`, date from `news:publication_date` else `lastmod`, title from `news:title`. Skip entries with empty `loc`.
- `parse_lastmod(s)`: try `jiff::Timestamp` (full W3C datetime with offset); else `jiff::civil::Date` (`YYYY-MM-DD`) at 00:00 UTC; else `None`.

Reading a tree (sitemap path and enrichment): a queue of child sitemaps, `visited: HashSet<String>` to break cycles, children fetched 5 at a time with `tokio::task::JoinSet` — or one at a time while every queued child is dated, so the stop rule below can cut in before a fetch it would make pointless (an undated child means the whole tree is read anyway, so concurrency costs nothing there). **No fixed cap on documents** (PRD: big sites spread recent URLs across many child sitemaps). Instead, `limit` bounds the work, newest first when the index allows it:
- The queue is ordered by the index's `<sitemap><lastmod>`, newest first; undated children go last, in document order. New children found in nested indexes are merged into the queue by the same rule.
- Keep a running set of kept items (after filter and `seen`). Stop fetching when **all** of these hold: at least `limit` kept items are dated; every child still in the queue is dated; and the `limit`-th newest kept date is newer than the newest `lastmod` left in the queue. Nothing unfetched can then beat the current top `limit`.
- Any undated child left in the queue means the rule can't prove anything, so keep reading. (That's the "when possible": sites with dated indexes stop early, others are read in full.)
- Enrichment uses its own stop rule: every scraped item is dated, or the queue is empty.

A child that fails to fetch or parse: on the sitemap path, return the error; in enrichment, skip it.

Items from a sitemap: `canonical_url(loc, sitemap_url)`, dedupe, filter, then step 8 sorts and cuts to `limit`.

`sitemap_urls_from_robots(txt)`: lines whose key, trimmed and lowercased, is `sitemap`; value trimmed. `join_key(url)` for enrichment = `match_key` with a trailing `/` trimmed.

### Fetching

`client()`:
- Default headers, copied from eto `apps/api/features/web-read/browser-headers.ts`:
  - `User-Agent: Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/128.0.0.0 Safari/537.36`
  - `Accept: text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8`
  - `Accept-Language: en-US,en;q=0.9`
- `timeout(30s)`; default redirects; gzip/brotli/deflate via reqwest features.
- No retries. No rate limiting beyond sitemap concurrency 5. Callers who want more wrap `feed_for` or configure their own client.

`get(client, url) -> Result<(Url, Option<String>, Vec<u8>)>`: `get_with` with no validators.

`get_with(client, url, cache_validators) -> Result<(Url, Option<String>, Vec<u8>, CacheValidators)>`:
- Sends `If-None-Match` / `If-Modified-Since` for whichever validators are set, and returns the response's `ETag` / `Last-Modified` verbatim.
- 304 → `NotModified`, checked before the 2xx check.
- Non-2xx → `Status`. Read with `response.chunk()` and stop at 20 MiB → `TooLarge` (protects against unbounded bodies; a hard limit, not configurable).
- If the body starts with `1f 8b`, gunzip with `flate2::read::GzDecoder`, same 20 MiB cap on output (`.take()`).

HTML decoding: charset from Content-Type → `encoding_rs::Encoding::for_label`, else UTF-8; `decode` (lossy).
`// ponytail: ignores <meta charset>; sniff the first 1 KiB for it if non-UTF-8 sites without a header charset show up.`

## CLI

```
html2feed [OPTIONS] <URL>

  -i, --include <PATTERN>   keep only item URLs matching (repeatable)
  -e, --exclude <PATTERN>   drop item URLs matching (repeatable; wins over include)
  -s, --item-selector <CSS>     each match is one item; the selectors below search inside it
      --link-selector <CSS>     item links: first match in each item, or every match on the
                                page without --item-selector [default: a[href]]
      --title-selector <CSS>    item title: text of the first match in the item
      --date-selector <CSS>     item date: `datetime` attribute or text of the first match
      --summary-selector <CSS>  item summary: text of the first match in the item
  -n, --limit <N>           max items [default: 100]
      --seen <FILE>         file of item ids to drop, one per line; `-` = stdin
      --mark-seen           append the ids of the items output to the --seen file
      --force-scrape        ignore any real feed on an HTML page
  -o, --output <FILE>       write the feed to FILE instead of stdout, replacing it only on success
      --fail-empty          exit 1 when the feed has no items (before --seen ids are dropped)
```

- stdout: one JSON Feed document, pretty when stdout is a terminal, else compact (one line), trailing newline.
- `--output <FILE>`: CLI only. Write what a piped stdout would get (compact, trailing newline) to `<FILE>.<pid>.tmp`, then rename it over `FILE`; nothing goes to stdout. `-` means stdout. A fetch error never touches `FILE`. Write or rename fails → remove the temp file, `html2feed: writing --output <file>: <err>`, exit 1, and `--mark-seen` does not run. No fsync: a feed lost to a power cut is rebuilt next run.
- stderr: each warning as `html2feed: warning: <text>`; on error, `html2feed: <Error display>`. Nothing when there is neither.
- Exit: 0 success (including an empty feed without `--fail-empty`), 1 runtime error, 2 usage error (clap default).
- `--fail-empty`: sets `Options::fail_empty`. On `Error::Empty`, print the warnings it holds, then `html2feed: feed has no items`, exit 1. Nothing goes to stdout or `--output`, and `--mark-seen` does not run.
- `--seen` file: lines trimmed; blank lines and lines starting with `#` ignored. Unreadable file → exit 1.
- `--mark-seen`: CLI only; the library never writes. After the feed is printed or written to `--output`, append the id of each output item to the `--seen` file, one per line. Append only, never a rewrite. Output items are never in the seen set, so no id already in the file is written again; repeats within the run are written once. If the file does not end in a newline, write one first. No items → file untouched. Write fails → `html2feed: writing --seen <file>: <err>`, exit 1 (the feed was already delivered, so the items come again next run). Without `--seen`, or with `--seen -` → exit 2.
- `#[tokio::main]`; `main` is ~40 lines: parse args, build `Options`, `feed_for(&client(), …)`, print.

Agent loop this enables:
```sh
html2feed https://example.com/blog --seen ids.txt --mark-seen > out.json
```

## Testing

Fixtures in `crates/html2feed/tests/fixtures/`, small and hand-written:
`rss2.xml`, `atom.xml` (relative links, one entry with no id), `feed.json`, `alternate.html` (two `rel=alternate`, one comments feed), `listing.html` (nav links, two anchors to one URL, a card region, an off-site link, a fragment link, a `mailto:`), `sitemap.xml` (with `lastmod` date-only and datetime, one `news:` entry), `sitemap-index.xml` (pointing at two children, one of which points back at the index), `sitemap.xml.gz`, `robots.txt`.

Unit tests (in-module `#[cfg(test)]`), one block per pure function:
- `glob_match`: the table above.
- `Filter`: exclude wins; include with no match; same-host default; `www.` on both sides.
- `canonical_url`: fragment dropped, query kept, `mailto:`/`javascript:` → None, relative resolved.
- `classify`: each fixture → right `Kind`; HTML served as `text/plain` → `Html`; a sitemap served as `text/xml` → `Sitemap`; RSS served as `application/octet-stream` → `Feed`. (A `text/html` header always means `Html`.)
- `parse_feed`: RSS, Atom, JSON Feed fixtures → expected titles, urls, dates; Atom entry without id gets its canonical link as id; relative links resolved.
- `discover_feed_links` + choice: skips comments feed.
- `parse_listing`: dedupe, longest title, self-link skipped, link selector, item mode (link choice, fields, same-URL merge), zero-match errors, warnings.
- `parse_sitemap`, `parse_lastmod`, `sitemap_urls_from_robots`.
- sort: dated desc then undated in original order; seen before limit.

Integration `tests/feed_for.rs`, wiremock serving fixtures, one test per path:
feed URL → `source: feed`; HTML with alternate → `discovered`; HTML without, `--item-selector` → `scrape` with dates from wiremock's `/robots.txt` → sitemap; `--force-scrape` on the alternate page → `scrape`; sitemap index with cycle → `sitemap`, terminates; dated index with `--limit 2` → the older child is never requested (wiremock `expect(0)`); index with an undated child → every child requested; 404 → `Error::Status`; include/exclude applied to a real feed; selectors on a discovered feed → a warning.

Live smoke, `#[ignore]`, run by hand (`cargo test -- --ignored`): `https://www.anthropic.com/research` with eto's patterns (`https://www.anthropic.com/research/**`, exclude `https://www.anthropic.com/research/team/**`) returns ≥ 5 items; a known RSS blog returns `source: feed`.

## Build order (for `/goal`)

Each step ends green on `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test`.

1. Workspace, both crates, deps, `Error`, `model.rs` with a serialization test against the example above.
2. `filter.rs` (glob, match key, canonical URL, Filter) + tests.
3. `classify.rs`, `feed.rs` + fixtures/tests.
4. `html.rs` (discovery, listing, title) + tests.
5. `sitemap.rs` + tests.
6. `fetch.rs`, `feed_for` orchestration + wiremock tests.
7. CLI + a test running `env!("CARGO_BIN_EXE_html2feed")` against wiremock for exit codes 0 / 1 / 2 and `--seen -`.
8. Live smoke by hand; `README.md` with install, usage, the agent loop.

Done = every **must** and **should** in `PRD.md` → Requirements met, checks green, live smoke passes.

## Known ceilings

Marked in code with `ponytail:` comments:
- `<meta charset>` not sniffed.
- Glob matcher is unmemoized recursion.
- A sitemap index with undated children is read in full; a huge undated index means many requests. `limit` only stops early when child `lastmod`s prove nothing newer is left.
- Enrichment errors are swallowed silently.
- No JS rendering; pages that build their listing client-side need their sitemap URL instead.
