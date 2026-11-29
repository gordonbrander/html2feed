# html2feed

Turn any URL into an RSS or [JSON Feed](https://jsonfeed.org/version/1.1).

If the URL is a feed (RSS, Atom, JSON Feed), or an HTML page that links to one, you get that feed. Otherwise you get a feed scraped and built from the page's links and sitemap.

A Rust library (`html2feed`) and a CLI (`html2feed-cli`, binary `html2feed`).

## Install

```sh
cargo install html2feed-cli
```

## Usage

```
html2feed [OPTIONS] <URL>

  -i, --include <PATTERN>   keep only item URLs matching (repeatable)
  -e, --exclude <PATTERN>   drop item URLs matching (Repeatable. Wins over include.)
  -s, --selector <CSS>      scrape only links inside these elements
  -n, --limit <N>           max items [default: 100]
      --seen <FILE>         file containing item ids to drop, one per line (`-` for stdin)
      --mark-seen           append the ids of the items output to the --seen file
      --force-scrape        ignore any real feed and scrape the feed from HTML
      --format <FORMAT>     json (default) or rss
```

JSON is pretty-printed in a terminal and compact (one line) when piped.

```sh
html2feed https://www.anthropic.com/research \
  -i 'https://www.anthropic.com/research/**' \
  -e 'https://www.anthropic.com/research/team/**' | jq '.items[].title'
```

Patterns are globs matched against origin + path (no query; a leading `www.` is ignored). `*` matches within one path segment, `**` matches across segments, and a pattern with no wildcard must match exactly. With no `--include`, scraped and sitemap items are limited to the page's own host.

Output: the JSON Feed goes to stdout. Errors go to stderr as `html2feed: …`, with exit code 1 (or 2 for bad arguments). An empty feed counts as success. The `_html2feed` field says where the items came from: `feed`, `discovered`, `scrape` or `sitemap`. `--format rss` prints RSS 2.0 instead, without that field.

Item ids are canonical URLs (or the source feed's own ids), so they stay the same from one run to the next.

### New items since the last run

html2feed keeps no state of its own. Pass it a file of the ids you've already seen, and `--mark-seen` appends the ids of the items it outputs to that file:

```sh
touch ids.txt
html2feed https://example.com/blog --seen ids.txt --mark-seen > out.json
```

The ids are marked as soon as the feed is printed. To mark them only after your own processing succeeds, leave `--mark-seen` off and append them yourself:

```sh
html2feed https://example.com/blog --seen ids.txt > out.json && process out.json && jq -r '.items[].id' out.json >> ids.txt
```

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
