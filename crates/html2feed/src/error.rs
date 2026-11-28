/// Every way `feed_for` and the pure steps can fail. Each message names the URL
/// (or selector) involved, so a caller can act on it.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid URL {0:?}")]
    InvalidUrl(String),
    #[error("fetching {url}: {source}")]
    Http { url: String, source: reqwest::Error },
    #[error("fetching {url}: HTTP {status}")]
    Status { url: String, status: u16 },
    #[error("fetching {url}: body over 20 MiB")]
    TooLarge { url: String },
    #[error("parsing feed {url}: {source}")]
    Feed {
        url: String,
        source: feed_rs::parser::ParseFeedError,
    },
    #[error("parsing sitemap {url}: {message}")]
    Sitemap { url: String, message: String },
    #[error("invalid CSS selector {selector:?}: {message}")]
    InvalidSelector { selector: String, message: String },
    #[error("selector {0:?} matched nothing on the page; the site may have changed")]
    SelectorMatchedNothing(String),
}
