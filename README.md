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
  -s, --item-selector <CSS>     each match is one item; the selectors below search inside it
      --link-selector <CSS>     item links: first match in each item, or every match on the
                                page without --item-selector [default: a[href]]
      --title-selector <CSS>    item title: text of the first match in the item
      --date-selector <CSS>     item date: `datetime` attribute or text of the first match
      --summary-selector <CSS>  item summary: text of the first match in the item
  -n, --limit <N>           max items [default: 100]
      --seen <FILE>         file containing item ids to drop, one per line (`-` for stdin)
      --mark-seen           append the ids of the items output to the --seen file
      --force-scrape        ignore any real feed and scrape the feed from HTML
      --format <FORMAT>     json (default) or rss
  -o, --output <FILE>       write the feed to FILE instead of stdout, replacing it only on success
      --fail-empty          exit 1 when the feed has no items (before --seen ids are dropped)
```

**Output**: Feed output goes to stdout, or to a file with `--output`. Errors go to stderr as `html2feed: …`, with exit code 1 (or 2 for bad arguments).

An empty feed counts as success and prints `html2feed: warning: feed has no items` on stderr. Pass `--fail-empty` to make it an error instead: exit 1 and no output. A run where every item is already in `--seen` is not an empty feed, so it stays silent either way.

JSON is pretty-printed in a terminal and compact (one line) when piped or written to a file. If you want RSS, `--format rss` prints RSS 2.0 instead.

## Extracting feeds from HTML

html2feed offers a few flags for improving a feed scraped from HTML:

```sh
html2feed https://www.anthropic.com/research \
  --include 'https://www.anthropic.com/research/**' \
  --exclude 'https://www.anthropic.com/research/team/**' \
  --link-selector '[data-component="Headline"] a'
```

`--include` and `--exclude` URL patterns are globs matched against origin + path

- `*` matches one path segment
- `**` matches across segments
- Query string and leading `www.` are ignored during matching

A pattern with no wildcard must match exactly. With no `--include`, scraped and sitemap items are limited to the page's own host.

### Selectors

By default every link on the page is an item. Selectors say which links, and where the rest of each item is.

`--link-selector` picks the item links by CSS instead of taking every link. In the example above, it keeps only the links inside headlines.

`--item-selector` matches the element that wraps one item, such as a card or an `<article>`. Each match becomes one item, and the other selectors search inside it:

```sh
html2feed https://example.com/blog \
  --item-selector 'article' \
  --link-selector 'h2 a' \
  --title-selector 'h2' \
  --date-selector 'time' \
  --summary-selector 'p.excerpt'
```

| Field | Comes from |
|---|---|
| URL | the first `--link-selector` match in the item, or its first link |
| Title | `--title-selector`, else the link text, else the sitemap |
| Date | `--date-selector`, else the sitemap |
| Summary | `--summary-selector` |

Dates are read from the element's `datetime` attribute, else its text, and must be RFC 3339 timestamps or `YYYY-MM-DD`. `--title-selector`, `--date-selector` and `--summary-selector` need `--item-selector`.

A selector that finds nothing or has no effect prints a `html2feed: warning: …` line on stderr and the feed is still output. If `--item-selector` or `--link-selector` finds nothing, that feed is empty: use `--fail-empty` to make it an error.

Upgrading from 0.2: an `--item-selector` or `--link-selector` that matches nothing is now a warning, not an error. Add `--fail-empty` to get exit 1.

Upgrading from 0.1: `--selector X` is now `--item-selector X` when `X` wraps one item, or `--link-selector 'X a'` when `X` is a region holding many.

## Getting new items since last run

To get only new items, you can pass `--seen` a file of the ids you've already seen, and `--mark-seen` will append ids to that file at the end of a run.

```sh
html2feed https://example.com/blog --seen ids.txt --mark-seen > out.json
```

The ids file is just a text file containing one item id per line (canonical URLs or the source feed's item ids).

## Polling a feed

To publish a feed, run html2feed on a schedule and write to a file your web server or feed reader can read:

```sh
html2feed https://example.com/blog --format rss --fail-empty -o /var/www/feeds/blog.xml
```

`--output` writes a temp file beside `FILE` and renames it into place, so readers never see a half-written feed and a failed run leaves the last good one alone. With `--fail-empty`, that includes a run that finds no items, such as after a site redesign. (A shell redirect, `> blog.xml`, empties the file before html2feed even starts.)

The rename replaces `FILE` rather than rewriting it: html2feed needs write access to the directory, a symlink at `FILE` is replaced by a regular file, and permissions come from your umask.

Leave out `--seen` and `--mark-seen` here: they output only new items, and feed readers already dedupe by item id.

### cron

```cron
0 6 * * * $HOME/.cargo/bin/html2feed https://example.com/blog --format rss --fail-empty -o /var/www/feeds/blog.xml
```

This runs daily at 06:00. Cron's `PATH` doesn't include `~/.cargo/bin`, so give the full path to the binary. Warnings and errors go to stderr, which cron mails to you. A machine that is asleep or off at 06:00 skips that day.

### systemd (Linux)

`~/.config/systemd/user/blog-feed.service`:

```ini
[Unit]
Description=Build RSS feed for example.com/blog

[Service]
Type=oneshot
ExecStart=%h/.cargo/bin/html2feed https://example.com/blog --format rss --fail-empty -o /var/www/feeds/blog.xml
```

`~/.config/systemd/user/blog-feed.timer`:

```ini
[Unit]
Description=Rebuild blog feed daily

[Timer]
OnCalendar=daily
Persistent=true

[Install]
WantedBy=timers.target
```

```sh
systemctl --user enable --now blog-feed.timer
loginctl enable-linger $USER   # keep it running while you're logged out
```

`Persistent=true` catches up on a run missed while the machine was off. A failed run shows in `systemctl --user --failed` and `journalctl --user -u blog-feed`.

### launchd (macOS)

`~/Library/LaunchAgents/com.example.blog-feed.plist`:

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>com.example.blog-feed</string>
  <key>ProgramArguments</key>
  <array>
    <string>/Users/you/.cargo/bin/html2feed</string>
    <string>https://example.com/blog</string>
    <string>--format</string><string>rss</string>
    <string>--fail-empty</string>
    <string>-o</string><string>/Users/you/Sites/feeds/blog.xml</string>
  </array>
  <key>StartCalendarInterval</key>
  <dict><key>Hour</key><integer>6</integer><key>Minute</key><integer>0</integer></dict>
  <key>StandardErrorPath</key><string>/tmp/blog-feed.err</string>
</dict>
</plist>
```

```sh
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/com.example.blog-feed.plist
```

launchd doesn't expand `~` or `$HOME`, so the paths must be absolute. A run missed while the Mac was asleep fires on wake.

## Library

the `html2feed` crate offers a library you can use in your own projects:

```rust
let (feed, warnings) = html2feed::feed_for(&html2feed::client(), "https://example.com/blog", &html2feed::Options {
    include: vec!["https://example.com/blog/*".into()],
    ..Default::default()
}).await?;
println!("{}", serde_json::to_string(&feed)?);
```

To poll a feed cheaply, keep `feed.source.cache_validators` (the feed's `ETag` and `Last-Modified`) and pass them back as `Options::cache_validators` next time. If the feed has not changed, the server answers 304 and `feed_for` returns `Error::NotModified` without downloading it. Validators are only returned when the URL is itself a feed.

The steps behind `feed_for` are pure functions, exported for callers who bring their own HTTP client or cached pages: `classify`, `parse_feed`, `discover_feed_links`, `parse_listing`, `parse_sitemap`, `Filter`, `glob_match`, `finish` and `to_rss`.

## Development

```sh
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
cargo test -- --ignored   # live smoke tests (network)
```
