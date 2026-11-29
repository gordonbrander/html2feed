# html2feed — PRD

## TLDR

Developers, scripters and AI agents who want to follow a website today have to check whether it has a feed, hunt for it, and — when there is none, which is common for research labs, think tanks and company "News" pages — write a one-off scraper. html2feed takes any URL and returns a JSON Feed: the site's own feed if it is one or links to one, otherwise one built from the page's links and the site's sitemap. It ships as a Rust crate other programs embed and a CLI you can pipe into `jq` or a cron job.

## User stories

- As a developer building a reader or monitoring tool, I want to turn any URL into feed items with one function call, so I can treat feed and feedless sites the same way. `dev`
- As someone scripting in a shell, I want `html2feed <url>` to print a JSON Feed, so I can pipe it into `jq`, diff it, or commit it. `shell`
- As an agent, I want to get updates from any URL with one command, so I can follow a source without writing a scraper or knowing whether it has a feed. `agent-updates`
- As an agent, I want the output to be compact, structured JSON with stable item ids, so I can tell what's new since my last look and spend few tokens doing it. `agent-ids`
- As an agent, when scraping picks up junk links, I want to retry with include/exclude patterns or a selector I worked out from the page, so I can fix the feed myself without a code change. `agent-tune`
- As an agent, when a fetch or selector fails, I want a clear error message on stderr and a non-zero exit, so I can tell "no updates" from "broken" and recover. `agent-errors`
- When a site has a feed but only advertises it in `<link rel="alternate">`, I want it found for me, so I don't have to view source. `discover`
- When a site has no feed, I want its listing page ("Research", "Blog") turned into items, so I can still follow it. `no-feed`
- When the listing page links to navigation, team bios or tag pages, I want to narrow items by URL pattern and CSS region, so the feed holds only articles. `narrow`
- When a site blocks non-browser clients, I want requests to look like a browser's, so I get the page and not a 403. `blocked`
- When the scraped page carries no dates, I want dates from the sitemap where it has them, so items sort newest first. `dates`

## Goals

- Any public URL a person would call "a site with updates" yields a usable feed, with no per-site code.
- A real feed, when one exists, is always preferred over a scraped one.
- The scraping fallback is tunable from configuration alone (patterns + CSS selectors), never code.
- The library is the product; the CLI adds nothing the library can't do.

### Non-goals

- Polling, scheduling, or storing state. html2feed keeps no state of its own; "new since last run" works by the caller passing seen ids in (see requirements). The only writes are opt-in and to files the caller names: `--mark-seen` appends to the seen file, and `--output` replaces the feed file. Scheduling is left to cron or systemd.
- Fetching every item page to extract full content, authors or summaries (v1).
- JavaScript rendering / headless browsers.
- Hosting a feed server or proxy.
- Atom output in v1 (designed for, not built).
- Heuristic "article detection" or ML in v1 — filters are explicit. Future: a heuristic fallback when no filters are given.

## Requirements

1. **must** — Given a URL whose response is RSS, Atom or JSON Feed, return it as JSON Feed 1.1. *(dev, shell, agent-updates)*
2. **must** — Given an HTML page with `<link rel="alternate">` of type `application/rss+xml`, `application/atom+xml` or `application/feed+json`, fetch the first such feed and return it. A real feed always wins; it is never merged with scraped links. *(discover)*
3. **must** — Given an HTML page with no such link, return a feed whose items are the page's same-site links: URL without fragment, deduped, document order, title = longest anchor text. *(no-feed, agent-updates)*
4. **must** — Support `include_urls` and `exclude_urls` as globs with wildcards anywhere: `*` matches within one path segment (no `/`), `**` matches any run of characters including `/` — e.g. `https://example.com/*/research/**`. A pattern with no wildcard is exact. Matched on origin + path, leading `www.` ignored, exclude wins over include, no include ⇒ same host only. *(narrow, agent-tune)*
5. **must** — Support CSS selectors for scraping: a link selector (which links are items) and an item selector (each match is one item, with its link, title, date and summary selected inside it). A selector that matches nothing or has no effect is a warning on stderr; the feed is still returned. *(narrow, agent-tune, agent-errors)*
6. **must** — Send browser-like request headers (User-Agent, Accept, Accept-Language). *(blocked)*
7. **must** — Item `id` is the canonical item URL (fragment dropped, query kept), or the source feed's own id, so it stays stable across runs. *(agent-ids)*
8. **must** — Given a URL that is a sitemap or sitemap index, return its URLs as items (filtered), dated by `lastmod` / `news:publication_date`, titled by `news:title`. No fixed cap on documents: read child sitemaps newest `lastmod` first and stop once nothing unread can beat the current newest N items; read in full when the index has no dates. Sort newest first. *(no-feed, dates)*
9. **must** — Return at most N items (default 100, `--limit`) on every path, after sorting. Sort order: dated items newest first, then undated items in document order. *(agent-ids, dates)*
10. **must** — CLI: `html2feed <url> [--include …] [--exclude …] [--item-selector …] [--link-selector …] [--limit N]` prints JSON Feed to stdout, errors and warnings to stderr, non-zero exit on failure. An empty feed is success with a warning, however it was built; `--fail-empty` makes it a failure. Empty is judged before seen ids are dropped, so a run with nothing new is not empty. *(shell, agent-errors)*
11. **should** — Optional seen ids in (`--seen <file>`, one id per line, `-` for stdin; library: a set in `Options`): return only items whose id is not in the set. The library reads the set, never writes it. The CLI appends the ids of the items it output to the seen file only when asked (`--mark-seen`). *(agent-ids)*
12. **should** — When scraping, enrich items with dates from the site's sitemap (`robots.txt` `Sitemap:` lines, else `/sitemap.xml`). *(dates)*
13. **should** — `--force-scrape` to skip feed discovery, for sites whose advertised feed is stale or partial. *(narrow, agent-tune)*
14. **should** — The library exposes the pure steps (classify, discover, parse listing, parse sitemap, filter) separately from fetching, so callers can bring their own HTTP client or cached HTML. *(dev)*
15. **could** — Read include / exclude / selector from a YAML or JSON config file. *(shell)*
16. **could** — Atom output. *(future)*
17. **could** — Fetch item pages for `<title>` / `og:` / `article:published_time` metadata, capped. *(no-feed, dates)*

## Proposal

A Cargo workspace with two crates:

- `crates/html2feed` (lib) — the core.
- `crates/html2feed-cli` (bin `html2feed`) — `clap` args → `Options` → `serde_json` to stdout.

Core flow, one function `feed_for(url, &Options) -> Result<Feed>`:

1. **Fetch** with browser headers (`reqwest`, rustls).
2. **Classify**: `text/html` (or a body starting with `<!doctype html` / `<html`) is HTML; a `<urlset>` / `<sitemapindex>` root is a sitemap; anything else goes to `feed-rs`, which detects RSS, Atom or JSON Feed itself. If `feed-rs` rejects it, that is the error.
3. **Feed** → parse with `feed-rs` (see below) → map to our `Feed` type.
4. **HTML** → look for `<link rel="alternate">` feed types; if found (and not forced to scrape), fetch it and go to 3. Otherwise **scrape**: `scraper` selects items and their links by the given selectors (default: every `a[href]`), resolves, filters (`include`/`exclude`/same-host), dedupes. Then **enrich** from the sitemap if found: join on URL to add `date_published`; sort: dated items first, newest first, then undated items in document order (a stable sort).
5. **Sitemap** → `roxmltree`; follow every child of an index breadth-first (bounded concurrency); filter all URLs; sort newest first; take the N latest.
6. **Seen** → if `Options.seen` is given, drop items whose id is in it. Last step, applies to every path the same way.

### Feed parsing: `feed-rs`

All feed input — a URL that is a feed, or one discovered via `rel="alternate"` — goes through `feed-rs`. We write no RSS, Atom or JSON Feed parser of our own.

- Parse with `feed_rs::parser::Builder`, setting `base_uri` to the feed's URL so relative links resolve, and an `id_generator` that uses the entry's first link (canonicalized: fragment dropped) when the entry has no id of its own. `feed-rs`'s default generator hashes fields, which would not match the URL ids the scrape and sitemap paths produce.
- `feed-rs` normalizes every format to one model (`feed_rs::model::Feed` / `Entry`). We map that model, and only that model, to ours:
  - feed: `title.content` → `title`; first `links` href → `home_page_url`; fetched URL → `feed_url`.
  - entry: `id` → `id`; first `links` href → `url`; `title.content` → `title`; `published`, else `updated` → `date_published` (RFC 3339); `summary.content` → `summary`; `content.body` → `content_html`.
- The mapping is one pure function, `from_feed_rs(feed_rs::model::Feed) -> Feed`, tested against RSS, Atom and JSON Feed fixtures.
- `feed-rs` is parse-only, so output is our own `serde` struct (below), not a `feed-rs` type.

Data: one small `Feed { title, home_page_url, feed_url, items: Vec<Item { id, url, title, date_published, summary, content_html }> }` (optional fields omitted when empty; scraped items have only `id`, `url`, `title` and maybe `date_published`) that serializes straight to JSON Feed 1.1 with `serde`. No `feed-rs` type leaks past `from_feed_rs`. Atom later is a second serializer over the same struct.

Dependencies: `feed-rs` (feed parsing), `reqwest` (HTTP), `scraper` (HTML + CSS selectors), `roxmltree` (sitemaps), `url` (resolution), `serde` / `serde_json` (output), `tokio`, and `clap` in the CLI only.

Pure functions (`classify`, `from_feed_rs`, `discover_feed_links`, `parse_listing`, `parse_sitemap`, `filter`) take strings and return values; only `feed_for` does I/O. The library is async (tokio via reqwest); the CLI uses `#[tokio::main]`.

Defaults: return the 100 newest items; title max 200 chars (from eto); feed title = page `<title>`. Unlike eto, no fixed cap on sitemap documents: big sites spread recent URLs across many child sitemaps. The limit bounds the work instead, stopping early when child `lastmod`s prove nothing newer is left.

## Rationale and alternatives

- **Do nothing / use eto.** eto solves this inside a TypeScript service, entangled with polling state and triage. html2feed pulls out the stateless core: URL (+ optional seen ids) → feed. Taking seen ids as an input rather than keeping a state file keeps storage out of the tool: a cron job keeps a text file, an agent keeps ids in memory, a service keeps a DB column — all call the same function.
- **Built-in state file (`--state ~/.html2feed/…`).** Easier for one-off use, but complects fetching with storage location, locking and eviction policy. Callers can do `html2feed https://example.com/blog --seen ids.txt --mark-seen`: the caller still owns the file and its location, and html2feed only appends to it.
- **Existing tools (RSS-Bridge, RSSHub, politepol, feed43).** They work by per-site bridges or hosted services. Per-site code is exactly what we want to avoid; hosted services complect fetching with serving.
- **Scrape always, ignore real feeds.** Simpler, but loses publisher-provided dates, summaries and content. Real feeds win.
- **Merge a discovered feed with scraped links.** Rejected: a feed and a page disagree on titles, dates and ids, and merging braids two sources into one result nobody can predict. Feed wins; `--force-scrape` is the escape hatch.
- **Heuristic article detection (readability-style, link density).** Less config, but unpredictable and hard to debug. Explicit patterns + selectors are boring and transparent; eto's packs show they cover real sites.
- **Fetch each item page for metadata.** Better titles/dates but N requests per run and fragile. Sitemap enrichment gets dates for one or two requests; item fetching is a *could*.
- **Pure core vs. fetch-everywhere.** Splitting parse from fetch keeps HTTP policy (headers, retries, caching) out of parsing, so callers with their own client or cached pages reuse the parsers, and tests need no network.
- **Pattern grammar: regex vs glob.** Regex is more powerful but noisy to write in YAML/shell (escaping `.` and `?`). A `*` / `**` glob is a small recursive matcher (literal pieces matched in order, anchored at both ends; `*` may not consume `/`, `**` may), needs no dependency, and covers middle wildcards like `/*/research/**`. `*` = one segment keeps `/blog/*` from swallowing `/blog/tag/x/page/2`; `**` is the explicit opt-in to depth.
- **`feed-rs` vs own parsers or per-format crates (`rss`, `atom_syndication`, `json-feed`).** `feed-rs` parses RSS 0.9–2.0, Atom and JSON Feed into one model and detects the format itself. Per-format crates would mean three models and our own detection; our own parser would mean owning every malformed-feed edge case. `feed-rs` is the gloves.
- **Sitemaps through `feed-rs`?** No: `feed-rs` does not read sitemaps, and a sitemap is a list of URLs, not a feed. `roxmltree` reads the two tags we need.

## Prior art

- eto feed adapters: `apps/api/features/feeds/html.ts`, `sitemap.ts`, `utils/links.ts`, `web-read/browser-headers.ts`; example configs in `packs/flf/docs/feed/*.yaml`.
- JSON Feed 1.1 spec (jsonfeed.org); sitemaps.org protocol; RSS/Atom autodiscovery (`rel="alternate"`).
- `feed-rs`, `scraper`, `reqwest` crates.
- RSS-Bridge, RSSHub, Feed43 — per-site or hosted approaches.

## Open questions

None open. Resolved in `SPEC.md`:

- Several `rel="alternate"` feeds: take the first whose title doesn't contain "comment", else the first.
- Strategy used: reported in the output as a JSON Feed extension, `_html2feed: { source, source_url }`.
- Timeouts and retries: 30s timeout, no retries; callers who want more pass their own `reqwest::Client`.
- include/exclude also filter a real feed's items when given; the same-host default and the selectors apply only to scraping and sitemaps.
