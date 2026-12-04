use crate::Format;
use std::{num::ParseIntError, time::Duration};
#[cfg(feature = "takumi")]
use url::Url;

/// Failures while preparing, capturing, or storing an image.
#[derive(Debug, thiserror::Error)]
#[cfg_attr(feature = "takumi", non_exhaustive)]
pub enum Error {
    /// Invalid configuration or markup.
    #[error("invalid OG image input: {0}")]
    Invalid(String),
    /// A URL could not be parsed.
    #[error("invalid OG image URL: {0}")]
    Url(#[from] url::ParseError),
    /// A template attribute is not a valid integer.
    #[error("invalid OG image attribute {attribute}: {source}")]
    Attribute {
        /// Attribute whose value could not be parsed.
        attribute: &'static str,
        /// Original integer parsing error.
        #[source]
        source: ParseIntError,
    },
    /// Rendering settings could not be serialized.
    #[error(transparent)]
    Serialization(#[from] serde_json::Error),
    /// An image response could not be constructed.
    #[error(transparent)]
    Response(#[from] laravel::axum::http::Error),
    /// The requested metadata is absent or expired.
    #[error("OG image metadata not found")]
    NotFound,
    /// A capture is temporarily unavailable. Jobs release without consuming an error.
    #[error("capture unavailable; retry in {0:?}")]
    RetryAfter(Duration),
    /// A provider rejected the request without a retry delay.
    #[error("capture provider returned HTTP {status}: screenshot request rejected")]
    Provider {
        /// HTTP status from the provider.
        status: u16,
    },
    /// Browser capture failed.
    #[error(transparent)]
    Browser(#[from] spatie_browsershot::Error),
    /// The provider did not return the requested encoding.
    #[error("capture did not return a {} image", expected.extension())]
    ImageEncoding {
        /// Required encoding.
        expected: Format,
    },
    /// The provider returned an image at a different size.
    #[error("capture returned dimensions {actual:?}; expected {expected:?}")]
    ImageDimensions {
        /// Required width and height in output pixels.
        expected: (u32, u32),
        /// Decoded width and height in output pixels.
        actual: (u32, u32),
    },
    /// An in-process renderer could not parse, lay out, draw, or encode the snapshot, or decode one of its fonts or images.
    #[cfg(feature = "takumi")]
    #[error("rendering failed: {0}")]
    Render(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// An in-process capture did not finish downloading its assets and rendering within this limit.
    #[cfg(feature = "takumi")]
    #[error("capture did not finish within {0:?}")]
    Timeout(Duration),
    /// A stylesheet, font, or image the snapshot loads answered without a successful response.
    /// Redirects are not followed.
    #[cfg(feature = "takumi")]
    #[error("asset {url} returned HTTP {status}")]
    Asset {
        /// Resolved asset URL.
        url: Url,
        /// HTTP status of the response.
        status: u16,
    },
    /// The provider returned a corrupt or incomplete image.
    #[error("capture returned an invalid image: {0}")]
    Image(#[from] image::ImageError),
    /// Cache, storage, queue, view, or HTTP client failure.
    #[error("{0}")]
    Framework(laravel::Error),
    /// Blocking browser task failed.
    #[error(transparent)]
    Task(#[from] tokio::task::JoinError),
}

// Laravel's error supports downcasting but deliberately does not implement std::error::Error.
impl From<laravel::Error> for Error {
    fn from(error: laravel::Error) -> Self {
        Self::Framework(error)
    }
}
