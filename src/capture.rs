mod browsershot;
mod cloudflare;
#[cfg(feature = "takumi")]
mod takumi;

pub use browsershot::BrowsershotCapture;
pub use cloudflare::CloudflareCapture;
#[cfg(feature = "takumi")]
pub use takumi::TakumiCapture;

use crate::{Error, Format, GenerationMetadata, ImageOptions};

/// The available capture backends. Optional backends add variants when their Cargo feature is enabled.
#[derive(Debug, Clone)]
#[cfg_attr(feature = "takumi", non_exhaustive)]
pub enum Capture {
    /// Local Chrome or an explicitly configured remote CDP browser.
    Browsershot(BrowsershotCapture),
    /// Cloudflare's HTTP screenshot API.
    Cloudflare(CloudflareCapture),
    /// In-process HTML and CSS rendering with Takumi, without a browser.
    #[cfg(feature = "takumi")]
    Takumi(TakumiCapture),
}

impl From<BrowsershotCapture> for Capture {
    fn from(value: BrowsershotCapture) -> Self {
        Self::Browsershot(value)
    }
}

impl From<CloudflareCapture> for Capture {
    fn from(value: CloudflareCapture) -> Self {
        Self::Cloudflare(value)
    }
}

#[cfg(feature = "takumi")]
impl From<TakumiCapture> for Capture {
    fn from(value: TakumiCapture) -> Self {
        Self::Takumi(value)
    }
}

impl Capture {
    /// Capture a trusted rendering snapshot. Callers outside `OgImage` must apply their shared limiter.
    ///
    /// # Errors
    /// Returns an error for invalid options, failed captures, or provider throttling.
    /// Image bytes are validated when stored by [`crate::OgImage::generate`].
    pub async fn capture(&self, metadata: &GenerationMetadata) -> Result<Vec<u8>, Error> {
        metadata.options.validate()?;
        match self {
            Self::Cloudflare(provider) => provider.capture(metadata).await,
            Self::Browsershot(provider) => provider.capture(metadata).await,
            #[cfg(feature = "takumi")]
            Self::Takumi(provider) => provider.capture(metadata).await,
        }
    }
}

pub(crate) fn validate_image(bytes: &[u8], options: &ImageOptions) -> Result<(), Error> {
    let format = match options.format {
        Format::Jpeg => image::ImageFormat::Jpeg,
        Format::Png => image::ImageFormat::Png,
        Format::Webp => image::ImageFormat::WebP,
    };
    if image::guess_format(bytes).ok() != Some(format) {
        return Err(Error::ImageEncoding {
            expected: options.format,
        });
    }
    let reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
    let actual = reader.into_dimensions()?;
    let expected = (
        options.width * options.scale,
        options.height * options.scale,
    );
    if actual != expected {
        return Err(Error::ImageDimensions { expected, actual });
    }
    image::load_from_memory_with_format(bytes, format)?;
    Ok(())
}
