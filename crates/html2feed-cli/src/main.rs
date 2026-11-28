use clap::Parser;
use html2feed::{Options, client, feed_for, to_rss};
use std::collections::HashSet;
use std::io::{IsTerminal, Read};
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
    /// Scrape only links inside these elements
    #[arg(short, long, value_name = "CSS")]
    selector: Option<String>,
    /// Max items
    #[arg(short = 'n', long, value_name = "N", default_value_t = 100)]
    limit: usize,
    /// File containing item ids to drop, one per line (`-` for stdin)
    #[arg(long, value_name = "FILE")]
    seen: Option<String>,
    /// Ignore any real feed and scrape the feed from HTML
    #[arg(long)]
    force_scrape: bool,
    /// Output format (RSS drops the `_html2feed` source field). JSON is
    /// pretty in a terminal, one line when piped.
    #[arg(long, value_enum, default_value_t = Format::Json)]
    format: Format,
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

#[tokio::main]
async fn main() -> ExitCode {
    let args = Args::parse();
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
        selector: args.selector,
        limit: args.limit,
        seen,
        force_scrape: args.force_scrape,
    };
    match feed_for(&client(), &args.url, &opts).await {
        Ok(feed) => {
            let out = match args.format {
                Format::Rss => to_rss(&feed),
                Format::Json if std::io::stdout().is_terminal() => {
                    serde_json::to_string_pretty(&feed).expect("serializes")
                }
                Format::Json => serde_json::to_string(&feed).expect("serializes"),
            };
            println!("{out}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("html2feed: {e}");
            ExitCode::FAILURE
        }
    }
}
