use clap::Parser;
use html2feed::{Error, Options, Selectors, client, feed_for, to_rss};
use std::collections::HashSet;
use std::io::{IsTerminal, Read, Seek, SeekFrom, Write};
use std::process::ExitCode;

/// Print a JSON Feed for any URL: its own feed, the feed it links to, or one
/// built from its links and sitemap.
#[derive(Parser)]
#[command(version)]
struct Args {
    url: String,
    /// Keep only item URLs matching (repeatable)
    #[arg(short, long, value_name = "PATTERN")]
    include: Vec<String>,
    /// Drop item URLs matching (Repeatable. Wins over include.)
    #[arg(short, long, value_name = "PATTERN")]
    exclude: Vec<String>,
    /// Each match is one item; the selectors below search inside it
    #[arg(short = 's', long, value_name = "CSS")]
    item_selector: Option<String>,
    /// Item links: first match in each item, or every match on the page
    /// without --item-selector [default: a[href]]
    #[arg(long, value_name = "CSS")]
    link_selector: Option<String>,
    /// Item title: text of the first match in the item
    #[arg(long, value_name = "CSS", requires = "item_selector")]
    title_selector: Option<String>,
    /// Item date: `datetime` attribute or text of the first match in the item
    #[arg(long, value_name = "CSS", requires = "item_selector")]
    date_selector: Option<String>,
    /// Item summary: text of the first match in the item
    #[arg(long, value_name = "CSS", requires = "item_selector")]
    summary_selector: Option<String>,
    /// Max items
    #[arg(short = 'n', long, value_name = "N", default_value_t = 100)]
    limit: usize,
    /// File containing item ids to drop, one per line (`-` for stdin)
    #[arg(long, value_name = "FILE")]
    seen: Option<String>,
    /// Append the ids of the items output to the --seen file
    #[arg(long, requires = "seen")]
    mark_seen: bool,
    /// Ignore any real feed and scrape the feed from HTML
    #[arg(long)]
    force_scrape: bool,
    /// Output format (RSS drops the `_html2feed` source field). JSON is
    /// pretty in a terminal, one line when piped.
    #[arg(long, value_enum, default_value_t = Format::Json)]
    format: Format,
    /// Write the feed to FILE instead of stdout, replacing it only on success
    #[arg(short, long, value_name = "FILE")]
    output: Option<String>,
    /// Exit 1 when the feed has no items (before --seen ids are dropped)
    #[arg(long)]
    fail_empty: bool,
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum Format {
    Json,
    Rss,
}

fn read_seen(file: &str) -> std::io::Result<HashSet<String>> {
    let mut text = String::new();
    match file {
        "-" => std::io::stdin().read_to_string(&mut text).map(|_| ())?,
        _ => text = std::fs::read_to_string(file)?,
    }
    Ok(text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(String::from)
        .collect())
}

/// Append `ids` to the seen file, one per line, skipping repeats within `ids`.
/// Ids already in the file never reach here: they were dropped from the feed.
fn append_seen<'a>(file: &str, ids: impl Iterator<Item = &'a str>) -> std::io::Result<()> {
    let mut batch = HashSet::new();
    let mut text = String::new();
    for id in ids.filter(|id| batch.insert(*id)) {
        text.push_str(id);
        text.push('\n');
    }
    if text.is_empty() {
        return Ok(());
    }
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .append(true)
        .open(file)?;
    // A file with no trailing newline would glue our first id onto its last
    // line. (The seek fails on an empty file, which needs no newline.)
    if f.seek(SeekFrom::End(-1)).is_ok() {
        let mut last = [0u8];
        f.read_exact(&mut last)?;
        if last[0] != b'\n' {
            text.insert(0, '\n');
        }
    }
    f.write_all(text.as_bytes())
}

/// Write `text` to a temp file beside `file`, then rename it over `file`:
/// a reader never sees a partial feed, and a failed run leaves the old one.
fn write_atomic(file: &str, text: &str) -> std::io::Result<()> {
    // The pid keeps overlapping runs for one target out of each other's temp file.
    let tmp = format!("{file}.{}.tmp", std::process::id());
    std::fs::write(&tmp, text)
        .and_then(|()| std::fs::rename(&tmp, file))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
}

#[tokio::main]
async fn main() -> ExitCode {
    let args = Args::parse();
    if args.mark_seen && args.seen.as_deref() == Some("-") {
        eprintln!("html2feed: --mark-seen needs a --seen file, not stdin");
        return ExitCode::from(2);
    }
    let seen = match args.seen.as_deref().map(read_seen).transpose() {
        Ok(seen) => seen.unwrap_or_default(),
        Err(e) => {
            eprintln!(
                "html2feed: reading --seen {}: {e}",
                args.seen.unwrap_or_default()
            );
            return ExitCode::FAILURE;
        }
    };
    let opts = Options {
        include: args.include,
        exclude: args.exclude,
        selectors: Selectors {
            item: args.item_selector,
            link: args.link_selector,
            title: args.title_selector,
            date: args.date_selector,
            summary: args.summary_selector,
        },
        limit: args.limit,
        seen,
        force_scrape: args.force_scrape,
        fail_empty: args.fail_empty,
        ..Options::default()
    };
    match feed_for(&client(), &args.url, &opts).await {
        Ok((feed, warnings)) => {
            for w in warnings {
                eprintln!("html2feed: warning: {w}");
            }
            let output = args.output.as_deref().filter(|f| *f != "-");
            let out = match args.format {
                Format::Rss => to_rss(&feed),
                Format::Json if output.is_none() && std::io::stdout().is_terminal() => {
                    serde_json::to_string_pretty(&feed).expect("serializes")
                }
                Format::Json => serde_json::to_string(&feed).expect("serializes"),
            };
            match output {
                None => println!("{out}"),
                Some(file) => {
                    if let Err(e) = write_atomic(file, &format!("{out}\n")) {
                        eprintln!("html2feed: writing --output {file}: {e}");
                        return ExitCode::FAILURE;
                    }
                }
            }
            // After the feed is delivered: a failed write means items come again
            // next run, never that they are marked seen without being delivered.
            if args.mark_seen {
                let file = args.seen.as_deref().unwrap_or_default();
                if let Err(e) = append_seen(file, feed.items.iter().map(|i| i.id.as_str())) {
                    eprintln!("html2feed: writing --seen {file}: {e}");
                    return ExitCode::FAILURE;
                }
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            if let Error::Empty(warnings) = &e {
                for w in warnings {
                    eprintln!("html2feed: warning: {w}");
                }
            }
            eprintln!("html2feed: {e}");
            ExitCode::FAILURE
        }
    }
}
