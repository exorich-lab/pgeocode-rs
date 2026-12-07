//! Error types for `pgeocode`.

use std::fmt;

/// Convenience result alias using [`Error`].
pub type Result<T> = std::result::Result<T, Error>;

/// Errors returned by `pgeocode` operations.
#[derive(Debug)]
pub enum Error {
    /// Country code is not in [`crate::COUNTRIES_VALID`].
    UnknownCountry(String),
    /// No download URLs were configured.
    EmptyDownloadUrls,
    /// HTTP download failed after trying all configured URLs.
    Http {
        /// The last URL attempted.
        url: String,
        /// Failure detail (status code or transport message).
        message: String,
    },
    /// Filesystem or stream I/O error.
    Io(std::io::Error),
    /// ZIP archive extraction error.
    Zip(zip::result::ZipError),
    /// CSV/TSV parsing or writing error.
    Csv(csv::Error),
    /// Invalid regex pattern passed to [`crate::Nominatim::query_location_with`].
    InvalidRegex(regex::Error),
    /// Unknown search column name.
    InvalidColumn(String),
    /// Coordinate or postal-code slices could not be broadcast together.
    LengthMismatch {
        /// Length of the `x` input.
        x_len: usize,
        /// Length of the `y` input.
        y_len: usize,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownCountry(country) => write!(
                f,
                "country={country} is not a known country code. See COUNTRIES_VALID for supported countries"
            ),
            Self::EmptyDownloadUrls => write!(f, "download URLs must contain at least one URL"),
            Self::Http { url, message } => write!(f, "download from {url} failed: {message}"),
            Self::Io(err) => write!(f, "I/O error: {err}"),
            Self::Zip(err) => write!(f, "ZIP error: {err}"),
            Self::Csv(err) => write!(f, "CSV error: {err}"),
            Self::InvalidRegex(err) => write!(f, "invalid search pattern: {err}"),
            Self::InvalidColumn(col) => write!(f, "unknown column: {col}"),
            Self::LengthMismatch { x_len, y_len } => write!(
                f,
                "x and y must have the same number of elements (got {x_len} and {y_len})"
            ),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            Self::Zip(err) => Some(err),
            Self::Csv(err) => Some(err),
            Self::InvalidRegex(err) => Some(err),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

impl From<zip::result::ZipError> for Error {
    fn from(err: zip::result::ZipError) -> Self {
        Self::Zip(err)
    }
}

impl From<csv::Error> for Error {
    fn from(err: csv::Error) -> Self {
        Self::Csv(err)
    }
}

impl From<regex::Error> for Error {
    fn from(err: regex::Error) -> Self {
        Self::InvalidRegex(err)
    }
}
