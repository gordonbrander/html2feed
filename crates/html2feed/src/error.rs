/// Every way `feed_for` and the pure steps can fail. Each message names the URL
/// (or selector) involved, so a caller can act on it.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The URL is not valid.
    #[error("invalid URL {0:?}")]
    InvalidUrl(String),
    #[error("fetching {url}: {source}")]
    /// The request failed.
    Http {
        /// The URL that failed.
        url: String,
        /// The underlying error.
        source: reqwest::Error,
    },
    /// The server returned a non-2xx status.
    #[error("fetching {url}: HTTP {status}")]
    Status {
        /// The URL that failed.
        url: String,
        /// The HTTP status code.
        status: u16,
    },
    /// The body is over 20 MiB.
    #[error("fetching {url}: body over 20 MiB")]
    TooLarge {
        /// The URL that failed.
        url: String,
    },
    /// The body is not a valid feed.
    #[error("parsing feed {url}: {source}")]
    Feed {
        /// The URL that failed.
        url: String,
        /// The underlying error.
        source: feed_rs::parser::ParseFeedError,
    },
    /// The body is not a valid sitemap.
    #[error("parsing sitemap {url}: {message}")]
    Sitemap {
        /// The URL that failed.
        url: String,
        /// What went wrong.
        message: String,
    },
    /// The CSS selector is not valid.
    #[error("invalid CSS selector {selector:?}: {message}")]
    InvalidSelector {
        /// The selector as given.
        selector: String,
        /// What went wrong.
        message: String,
    },
    /// The CSS selector matched no elements.
    #[error("selector {0:?} matched nothing on the page; the site may have changed")]
    SelectorMatchedNothing(String),
    /// The item selector matched elements, but none of them holds a link.
    #[error(
        "no link matching {link:?} inside any element matching item selector {item:?} ({count} matched)"
    )]
    NoItemLinks {
        /// The item selector as given.
        item: String,
        /// The link selector searched for: the one given, or `a[href]`.
        link: String,
        /// How many elements the item selector matched.
        count: usize,
    },
}
