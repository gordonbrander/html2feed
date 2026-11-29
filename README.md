# html2feed

Turn any URL into an RSS or [JSON Feed](https://jsonfeed.org/version/1.1).

If the URL is a feed (RSS, Atom, JSON Feed), or an HTML page that links to one, you get the feed. Otherwise you get a feed scraped and built from the page's links and sitemap.

## Install

```sh
cargo install html2feed-cli
```

## Usage

```
html2feed [OPTIONS] <URL>

  -i, --include <PATTERN>   keep only item URLs matching (repeatable)
  -e, --exclude <PATTERN>   drop item URLs matching (Repeatable. Wins over include.)
  -s, --selector <CSS>      scrape only links matching, or inside, these elements
  -n, --limit <N>           max items [default: 100]
      --seen <FILE>         file containing item ids to drop, one per line (`-` for stdin)
      --mark-seen           append the ids of the items output to the --seen file
      --force-scrape        ignore any real feed and scrape the feed from HTML
      --format <FORMAT>     json (default) or rss
```

**Output**: Feed output goes to stdout. Errors go to stderr as `html2feed: …`, with exit code 1 (or 2 for bad arguments). Empty feeds count as success.

JSON is pretty-printed in a terminal and compact (one line) when piped. If you want RSS, `--format rss` prints RSS 2.0 instead.

## Get new items since last run

To get only new items, you can pass `--seen` a file of the ids you've already seen, and `--mark-seen` will append ids to that file at the end of a run.

```sh
html2feed https://example.com/blog --seen ids.txt --mark-seen > out.json
```

The ids file is just a text file containing one item id per line (canonical URLs or the source feed's item ids).

## Extracting feeds from HTML

html2feed offers a few flags for improving a feed scraped from HTML:

```sh
html2feed https://www.anthropic.com/research \
  --include 'https://www.anthropic.com/research/**' \
  --exclude 'https://www.anthropic.com/research/team/**' \
  --selector '[data-component="Headline"]'
```

`--include` and `--exclude` URL patterns are globs matched against origin + path

- `*` matches one path segment
- `**` matches across segments
- Query string and leading `www.` are ignored during matching

A pattern with no wildcard must match exactly. With no `--include`, scraped and sitemap items are limited to the page's own host.

`--selector` lets you narrow the links that will be included as feed items to only those that match or are inside an element that matches.

## Library

the `html2feed` crate offers a library you can use in your own projects:

```rust
let feed = html2feed::feed_for(&html2feed::client(), "https://example.com/blog", &html2feed::Options {
    include: vec!["https://example.com/blog/*".into()],
    ..Default::default()
}).await?;
println!("{}", serde_json::to_string(&feed)?);
```

The steps behind `feed_for` are pure functions, exported for callers who bring their own HTTP client or cached pages: `classify`, `parse_feed`, `discover_feed_links`, `parse_listing`, `parse_sitemap`, `Filter`, `glob_match`, `finish` and `to_rss`.

## Development

```sh
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
cargo test -- --ignored   # live smoke tests (network)
```
