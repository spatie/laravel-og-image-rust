use crate::{Error, Format, GenerationMetadata, ImageOptions};
use cssparser::{ParseError, Parser, Token};
use futures_util::{
    StreamExt,
    future::{join_all, try_join_all},
};
use laravel::{
    http::client::{self, Client},
    time::ToSpan,
};
use std::{
    borrow::Cow,
    collections::{BTreeSet, HashMap, HashSet},
    fmt, mem,
    sync::Arc,
    time::Duration,
};
use takumi::prelude::{
    Bitmap, FontResource, FontSource, Fonts, FromHtmlOptions, ImageSource, Node, OutputFormat,
    ParsedHtml, Quality, RenderNeeds, RenderOptions, StyleSheet, Viewport,
};
use tokio::task::spawn_blocking;
use url::{Origin, Url};

/// The largest stylesheet, font, or image a render downloads.
const MAX_ASSET_BYTES: usize = 16 * 1024 * 1024;

/// The time limit for downloading assets and rendering, as for the browser backends.
const CAPTURE_TIMEOUT: Duration = Duration::from_secs(90);

/// In-process HTML and CSS rendering with [Takumi](https://takumi.kane.tw), without a browser.
///
/// Renders the cached snapshot. Linked stylesheets, `@font-face` files, and images load from the
/// page's origin and from origins added with [`Self::allow_origin`]. Takumi reads no system fonts.
/// Scripts do not run, and Takumi supports a subset of browser CSS.
#[derive(Clone)]
#[must_use]
pub struct TakumiCapture {
    fonts: Fonts,
    origins: Vec<Origin>,
    client: Client,
}

impl fmt::Debug for TakumiCapture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let origins: Vec<_> = self
            .origins
            .iter()
            .map(Origin::ascii_serialization)
            .collect();
        f.debug_struct("TakumiCapture")
            .field("origins", &origins)
            .finish_non_exhaustive()
    }
}

impl Default for TakumiCapture {
    fn default() -> Self {
        Self::new()
    }
}

impl TakumiCapture {
    /// Render without registered fonts. Pages load theirs with `@font-face`.
    pub fn new() -> Self {
        Self {
            fonts: Fonts::default(),
            origins: Vec::new(),
            // One client shares its connections across captures and clones. A response's timeout
            // limits each wait for more of its body; the capture limits the total.
            client: Client::new()
                .timeout(30.seconds())
                .configure_transport(|transport| {
                    transport.redirect(client::reqwest::redirect::Policy::none())
                }),
        }
    }

    /// Register a TTF, OTF, WOFF, or WOFF2 font for every render, such as one embedded with `include_bytes!`.
    /// Text falls back to registered families when its `font-family` names no loaded face.
    ///
    /// # Errors
    /// Returns [`Error::Render`] if the bytes are not a usable font.
    pub fn font(mut self, bytes: impl Into<Cow<'static, [u8]>>) -> Result<Self, Error> {
        self.fonts
            .register(FontResource::new(bytes.into()))
            .map_err(render_error)?;
        Ok(self)
    }

    /// Also load stylesheets, fonts, and images from this URL's origin, such as a CDN or font service.
    ///
    /// # Errors
    /// Returns an error unless the URL is absolute HTTP(S) without credentials.
    pub fn allow_origin(mut self, url: &str) -> Result<Self, Error> {
        self.origins.push(crate::template::http_url(url)?.origin());
        Ok(self)
    }

    pub(super) async fn capture(&self, metadata: &GenerationMetadata) -> Result<Vec<u8>, Error> {
        tokio::time::timeout(CAPTURE_TIMEOUT, self.render(metadata))
            .await
            .map_err(|_| Error::Timeout(CAPTURE_TIMEOUT))?
    }

    async fn render(&self, metadata: &GenerationMetadata) -> Result<Vec<u8>, Error> {
        // Parsing, decoding and rendering are CPU-bound, so they run off the async runtime.
        let html = metadata.html.clone();
        let parsed = spawn_blocking(move || takumi::parse_html(&html, FromHtmlOptions::default()))
            .await?
            .map_err(render_error)?;
        let base = match &parsed.base_href {
            Some(href) => metadata.page_url.join(href)?,
            None => metadata.page_url.clone(),
        };
        let mut origins = self.origins.clone();
        origins.push(metadata.page_url.origin());
        let assets = Assets {
            base,
            origins,
            client: &self.client,
        };

        let sheets = try_join_all(parsed.links.iter().map(|link| async {
            // The snapshot carries the page's whole head, so a stylesheet the card may not use,
            // such as a cookie banner's from a CDN, is skipped rather than failing the capture.
            let url = match assets.resolve(&link.href) {
                Ok(url) => url,
                Err(error) => {
                    tracing::warn!(
                        page = %metadata.page_url,
                        %error,
                        "skipped an OG image stylesheet that may not be loaded"
                    );
                    return Ok(None);
                }
            };
            let bytes = assets.fetch(&url).await?;
            Ok::<_, Error>(Some((url, bytes)))
        }))
        .await?;
        let viewport = viewport(&metadata.options);
        let document =
            Arc::new(spawn_blocking(move || Document::new(parsed, sheets, viewport)).await?);
        let mut fonts = self.fonts.clone();
        let mut images = HashMap::new();
        let mut requested = HashSet::new();
        let mut font_failures = Vec::new();

        // Loading a face's file can reveal which other faces its text falls back to.
        loop {
            let mut needs = document.needs(&fonts, &images).await?;
            // `url(#id)` names an element of the document, such as an SVG paint server, not a file.
            let mut unrequested = |urls: BTreeSet<String>| -> Vec<String> {
                urls.into_iter()
                    .filter(|url| !url.trim_start().starts_with('#'))
                    .filter(|url| requested.insert(url.clone()))
                    .collect()
            };
            let font_urls = unrequested(mem::take(&mut needs.font_files));
            let image_urls = unrequested(mem::take(&mut needs.images));
            if font_urls.is_empty() && image_urls.is_empty() {
                report(&metadata.page_url, &needs);
                // A failed source is fine when a later one drew its text, as in a browser.
                if needs.unresolved_families.is_empty() && needs.missing_characters.is_empty() {
                    break;
                }
                if let Some(error) = font_failures.into_iter().next() {
                    return Err(error);
                }
                break;
            }
            let (font_files, image_files) = futures_util::join!(
                join_all(font_urls.iter().map(|url| assets.load(url))),
                try_join_all(image_urls.iter().map(|url| assets.load(url))),
            );
            let image_files = image_files?;
            let failures;
            let decoded;
            (fonts, failures, decoded) = spawn_blocking(move || {
                decode(
                    fonts,
                    font_urls.into_iter().zip(font_files),
                    image_urls.into_iter().zip(image_files),
                )
            })
            .await?;
            font_failures.extend(failures);
            images.extend(decoded?);
        }

        let format = output_format(&metadata.options);
        spawn_blocking(move || {
            let bitmap = takumi::render(document.options(&fonts, images)).map_err(render_error)?;
            let bitmap = on_white(bitmap);
            let mut bytes = Vec::new();
            takumi::write_image(&bitmap, &mut bytes, format).map_err(render_error)?;
            Ok(bytes)
        })
        .await?
    }
}

type Decoded = (
    Fonts,
    Vec<Error>,
    Result<Vec<(Arc<str>, ImageSource)>, Error>,
);

/// Loads one round's downloaded font files and decodes its images.
///
/// A font file that failed to download or decode is marked as failed, so its rule moves on to
/// its next source, which the next round loads. An image that fails fails the capture.
fn decode(
    mut fonts: Fonts,
    font_files: impl Iterator<Item = (String, Result<Vec<u8>, Error>)>,
    image_files: impl Iterator<Item = (String, Vec<u8>)>,
) -> Decoded {
    let mut failures = Vec::new();
    for (url, bytes) in font_files {
        let loaded = bytes.and_then(|bytes| {
            fonts
                .load_font_file(url.as_str(), FontSource::from(bytes))
                .map_err(|error| decode_error(&url, error))
        });
        if let Err(error) = loaded {
            fonts = fonts.with_failed_font_files(std::slice::from_ref(&url));
            failures.push(error);
        }
    }
    let images = image_files
        .map(|(url, bytes)| {
            let image =
                ImageSource::from_bytes(&bytes).map_err(|error| decode_error(&url, error))?;
            Ok((Arc::from(url), image))
        })
        .collect();
    (fonts, failures, images)
}

/// A parsed snapshot, ready to report what it loads or to render.
struct Document {
    node: Node,
    stylesheet: Arc<StyleSheet>,
    viewport: Viewport,
}

impl Document {
    /// Combines the snapshot with its downloaded stylesheets, given in link order.
    fn new(parsed: ParsedHtml, sheets: Vec<Option<(Url, Vec<u8>)>>, viewport: Viewport) -> Self {
        let mut sheets = sheets.into_iter();
        let css = parsed.css_with_links(|_| {
            let (url, bytes) = sheets.next().flatten()?;
            // Decoding CSS drops a byte order mark, which would otherwise start the first selector.
            let css = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
            Some(rebase(&String::from_utf8_lossy(css), &url))
        });
        Self {
            node: parsed.node,
            stylesheet: Arc::new(StyleSheet::parse_owned_list_loosy(css)),
            viewport,
        }
    }

    fn options<'f>(
        &self,
        fonts: &'f Fonts,
        images: HashMap<Arc<str>, ImageSource>,
    ) -> RenderOptions<'f> {
        RenderOptions::builder()
            .viewport(self.viewport)
            .node(self.node.clone())
            .fonts(fonts)
            .images(images)
            .stylesheet(Arc::clone(&self.stylesheet))
            .build()
    }

    /// The fonts and images the layout still needs; it runs off the async runtime.
    async fn needs(
        self: &Arc<Self>,
        fonts: &Fonts,
        images: &HashMap<Arc<str>, ImageSource>,
    ) -> Result<RenderNeeds, Error> {
        let (document, fonts, images) = (Arc::clone(self), fonts.clone(), images.clone());
        Ok(spawn_blocking(move || takumi::needs(document.options(&fonts, images))).await?)
    }
}

/// Log what the image will lack: missing glyphs as a warning, and dropped CSS for debugging templates.
fn report(page_url: &Url, needs: &RenderNeeds) {
    if !needs.missing_characters.is_empty() {
        let characters: String = needs.missing_characters.iter().collect();
        tracing::warn!(
            page = %page_url,
            characters,
            "OG image text has characters that no loaded font draws"
        );
    }
    if !needs.ignored_declarations.is_empty() {
        let declarations: Vec<_> = needs
            .ignored_declarations
            .iter()
            .map(ToString::to_string)
            .collect();
        tracing::debug!(
            page = %page_url,
            declarations = declarations.join("; "),
            "Takumi ignored CSS it does not support"
        );
    }
}

/// Where a snapshot's assets resolve and which origins they may load from.
struct Assets<'c> {
    base: Url,
    origins: Vec<Origin>,
    client: &'c Client,
}

impl Assets<'_> {
    fn resolve(&self, reference: &str) -> Result<Url, Error> {
        let url = self.base.join(reference.trim())?;
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
            || !self.origins.contains(&url.origin())
        {
            return Err(Error::Invalid(format!(
                "asset origin {} is not allowed",
                url.origin().ascii_serialization()
            )));
        }
        Ok(url)
    }

    /// Load an asset by the reference the snapshot wrote: a `data:` URL, or a URL on an allowed origin.
    async fn load(&self, reference: &str) -> Result<Vec<u8>, Error> {
        if reference
            .get(..5)
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case("data:"))
        {
            return data_url::DataUrl::process(reference)
                .ok()
                .and_then(|url| url.decode_to_vec().ok())
                .map(|(bytes, _)| bytes)
                .ok_or_else(|| Error::Invalid("invalid data: URL asset".into()));
        }
        self.fetch(&self.resolve(reference)?).await
    }

    /// Download an asset without following redirects, which could leave the allowed origins.
    async fn fetch(&self, url: &Url) -> Result<Vec<u8>, Error> {
        let response = self
            .client
            .get(url.as_str())
            .stream()
            .await
            .map_err(|error| Error::Framework(error.into()))?;
        if !response.successful() {
            return Err(Error::Asset {
                url: url.clone(),
                status: response.status().as_u16(),
            });
        }
        let mut bytes = Vec::new();
        let mut chunks = response.chunks();
        while let Some(chunk) = chunks.next().await {
            let chunk = chunk.map_err(|error| Error::Framework(error.into()))?;
            if bytes.len() + chunk.len() > MAX_ASSET_BYTES {
                return Err(Error::Invalid(format!(
                    "asset {url} is larger than {} MiB",
                    MAX_ASSET_BYTES / 1024 / 1024
                )));
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }
}

/// A linked stylesheet with its relative `url()`s made absolute against its own URL.
/// Takumi reports URLs as written, so they would otherwise resolve against the page.
fn rebase(css: &str, base: &Url) -> String {
    let mut output = String::with_capacity(css.len());
    rebase_tokens(&mut Parser::new(css), base, &mut output);
    output
}

fn rebase_tokens(parser: &mut Parser<'_>, base: &Url, output: &mut String) {
    loop {
        let start = parser.position();
        let Ok(token) = parser.next_including_whitespace_and_comments().cloned() else {
            return;
        };
        let closing = match token {
            Token::UnquotedUrl(reference) => {
                push_url(output, base, &reference, parser.slice_from(start));
                continue;
            }
            Token::Function(name) if name.eq_ignore_ascii_case("url") => {
                let reference = parser
                    .parse_nested_block(|block| {
                        Ok::<_, ParseError<()>>(block.expect_string()?.to_string())
                    })
                    .ok();
                let original = parser.slice_from(start);
                match reference {
                    Some(reference) => push_url(output, base, &reference, original),
                    None => output.push_str(original),
                }
                continue;
            }
            Token::Function(_) | Token::ParenthesisBlock => ')',
            Token::SquareBracketBlock => ']',
            Token::CurlyBracketBlock => '}',
            _ => {
                output.push_str(parser.slice_from(start));
                continue;
            }
        };
        output.push_str(parser.slice_from(start));
        let _ = parser.parse_nested_block(|block| {
            rebase_tokens(block, base, output);
            Ok::<_, ParseError<()>>(())
        });
        output.push(closing);
    }
}

fn push_url(output: &mut String, base: &Url, reference: &str, original: &str) {
    let reference = reference.trim();
    let absolute =
        (!reference.is_empty() && !reference.starts_with('#') && Url::parse(reference).is_err())
            .then(|| base.join(reference).ok())
            .flatten();
    match absolute {
        Some(url) => {
            output.push_str("url(");
            // Writing to a String cannot fail.
            let _ = cssparser::serialize_string(url.as_str(), output);
            output.push(')');
        }
        None => output.push_str(original),
    }
}

/// The image painted over white, as a browser paints its canvas, so that transparent areas
/// do not encode as black JPEG pixels.
fn on_white(bitmap: Bitmap) -> Bitmap {
    let (width, height) = (bitmap.width(), bitmap.height());
    let mut data = bitmap.into_raw();
    let (pixels, _) = data.as_chunks_mut::<4>();
    for pixel in pixels {
        let alpha = u32::from(pixel[3]);
        for channel in &mut pixel[..3] {
            let blended = (u32::from(*channel) * alpha + 255 * (255 - alpha) + 127) / 255;
            *channel = u8::try_from(blended).unwrap_or(u8::MAX);
        }
        pixel[3] = u8::MAX;
    }
    Bitmap::from_raw(width, height, data).expect("blending keeps the bitmap's dimensions")
}

#[expect(
    clippy::cast_precision_loss,
    reason = "validated scales are 1–3, exactly representable as f32"
)]
fn viewport(options: &ImageOptions) -> Viewport {
    Viewport::new((
        options.width * options.scale,
        options.height * options.scale,
    ))
    .with_device_pixel_ratio(options.scale as f32)
}

fn output_format(options: &ImageOptions) -> OutputFormat {
    let quality = options.quality.map_or_else(Quality::default, Quality::new);
    match options.format {
        Format::Png => OutputFormat::Png,
        Format::Jpeg => OutputFormat::Jpeg { quality },
        Format::Webp => OutputFormat::WebP { quality },
    }
}

fn render_error(error: impl std::error::Error + Send + Sync + 'static) -> Error {
    Error::Render(Box::new(error))
}

fn decode_error(reference: &str, error: impl std::error::Error + Send + Sync + 'static) -> Error {
    let reference = if reference.starts_with("data:") {
        "data: URL".into()
    } else {
        reference.to_owned()
    };
    render_error(DecodeError {
        reference,
        source: Box::new(error),
    })
}

/// A downloaded font or image that Takumi could not read.
#[derive(Debug, thiserror::Error)]
#[error("could not decode asset {reference}: {source}")]
struct DecodeError {
    reference: String,
    #[source]
    source: Box<dyn std::error::Error + Send + Sync>,
}
