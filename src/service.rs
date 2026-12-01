use crate::hooks::Hooks;
use crate::{
    Capture, Config, Error, GenerateOgImageJob, ImageOptions, Template, capture, template,
};

use laravel::{
    axum::{
        body::Body,
        extract::Path,
        http::{StatusCode, header},
        response::{IntoResponse, Response},
    },
    cache,
    container::Inject,
    queue, rate_limit,
    routing::Router,
    storage,
    time::ToSpan,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::Duration;
use url::Url;

/// Cached immutable rendering snapshot. Keep the cache private: templates may contain drafts.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GenerationMetadata {
    /// Original page URL, with the preview parameter removed.
    pub page_url: Url,
    /// URL for browser-based template inspection.
    pub preview_url: Url,
    /// Complete preview HTML, including the page's head and an absolute base URL.
    pub html: String,
    /// Resolved capture options.
    pub options: ImageOptions,
}

/// An image's public identifier and URLs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Image {
    /// SHA-256 rendering hash and extension.
    pub filename: String,
    /// Stable URL through the application route.
    pub url: Url,
    /// Storage-relative path.
    pub path: String,
}

/// Prepared page HTML and its optional image.
#[derive(Debug, Clone)]
pub struct PreparedPage {
    /// Normal HTML with social tags, or just the template in preview mode.
    pub html: String,
    /// Absent when neither a template nor a fallback template exists.
    pub image: Option<Image>,
}

/// OG-image service, registered as a framework singleton for routes and queued jobs.
#[derive(Debug, Clone)]
pub struct OgImage {
    pub(crate) config: Config,
    capture: Capture,
    pub(crate) hooks: Hooks,
}

impl OgImage {
    /// Validate configuration and select a capture backend.
    ///
    /// # Errors
    /// Returns an error for invalid URLs, image settings, lifetimes, route prefix,
    /// preview parameter, or storage path. No services are contacted.
    pub fn new(config: Config, capture: impl Into<Capture>) -> Result<Self, Error> {
        template::http_url(config.base_url.as_str())?;
        if let Some(url) = &config.fallback_url {
            template::http_url(url.as_str())?;
        }
        config.image.validate()?;
        if config.metadata_ttl.is_zero()
            || config.lock_timeout.is_zero()
            || config.preview_parameter.is_empty()
            || !config.route_prefix.starts_with('/')
            || config.route_prefix.contains(['?', '#', '{', '}'])
            || config
                .path
                .split('/')
                .any(|p| p.is_empty() || p == "." || p == "..")
        {
            return Err(Error::Invalid(
                "invalid lifetime, preview parameter, route prefix, or storage path".into(),
            ));
        }
        Ok(Self {
            config,
            capture: capture.into(),
            hooks: Hooks::default(),
        })
    }

    /// Register the image endpoint on a framework router.
    pub fn routes(&self, router: &mut Router) {
        router.get(
            &format!(
                "{}/{{filename}}",
                self.config.route_prefix.trim_end_matches('/')
            ),
            serve,
        );
    }

    /// Prepare trusted application HTML. The fallback template is used only if none is present.
    /// Call this only for successful HTML responses, not JSON, redirects, or streams.
    ///
    /// # Errors
    /// Returns URL, template, rendering, hook, or cache errors. Malformed numeric
    /// template attributes return [`Error::Attribute`] with the original parsing error.
    pub async fn prepare(
        &self,
        page_url: &str,
        html: &str,
        fallback: Option<&Template>,
    ) -> Result<PreparedPage, Error> {
        let mut page_url = template::http_url(page_url)?;
        let preview = page_url
            .query_pairs()
            .any(|(k, _)| k == self.config.preview_parameter);
        let query: Vec<_> = page_url
            .query_pairs()
            .filter(|(k, _)| k != &self.config.preview_parameter)
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        page_url.set_query(None);
        page_url.set_fragment(None);
        if !query.is_empty() {
            page_url.query_pairs_mut().extend_pairs(query);
        }
        if let Some(resolve) = &self.hooks.resolve_url {
            page_url = resolve(&page_url)?;
            template::http_url(page_url.as_str())?;
        }
        let resolved_fallback = if fallback.is_none() && !template::has_template(html)? {
            self.hooks
                .fallback
                .as_ref()
                .map(|callback| callback(&page_url))
                .transpose()?
                .flatten()
        } else {
            None
        };
        let html = template::with_fallback(html, fallback.or(resolved_fallback.as_ref()))?;
        if let Some(url) = template::direct_url(&html)? {
            return Ok(PreparedPage {
                html: template::social_tags(&html, url.as_str())?,
                image: None,
            });
        }
        let Some((content, options, head)) = template::extract(&html, &self.config.image)? else {
            return Ok(PreparedPage { html, image: None });
        };
        let snapshot = match &self.hooks.render {
            Some(render) => render(&page_url, &head, &content, &options)?,
            None => template::preview(&page_url, &head, &content, &options)?,
        };
        let hash = format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "og-image-v1\0{snapshot}\0{}",
                    serde_json::to_string(&options)?
                )
                .as_bytes()
            )
        );
        let filename = format!("{hash}.{}", options.format.extension());
        let image = self.image(&filename)?;
        let mut preview_url = page_url.clone();
        preview_url
            .query_pairs_mut()
            .append_pair(&self.config.preview_parameter, "");
        let metadata = GenerationMetadata {
            page_url,
            preview_url,
            html: snapshot,
            options,
        };
        cache::add(
            &Self::metadata_key(&filename),
            &metadata,
            self.config.metadata_ttl,
        )
        .await?;
        let output = if preview {
            metadata.html
        } else {
            template::social_tags(&html, image.url.as_str())?
        };
        Ok(PreparedPage {
            html: output,
            image: Some(image),
        })
    }

    /// Look up generation metadata. No capture or page fetch occurs.
    ///
    /// # Errors
    /// Returns [`Error::NotFound`] for malformed filenames, or a cache error.
    /// Missing or expired metadata returns `Ok(None)`.
    pub async fn metadata(&self, filename: &str) -> Result<Option<GenerationMetadata>, Error> {
        template::filename_format(filename)?;
        Ok(cache::get(&Self::metadata_key(filename)).await?)
    }

    /// Fetch a trusted page, discover its template, and generate its image now.
    /// Never pass arbitrary visitor-controlled URLs: page and browser fetches can reach private networks.
    ///
    /// # Errors
    /// Returns an error for invalid URLs, failed page requests, missing templates,
    /// or any failure from [`Self::prepare`] or [`Self::generate`].
    pub async fn generate_for_url(&self, page_url: &str) -> Result<Image, Error> {
        template::http_url(page_url)?;
        let response = laravel::http::client::get(page_url)
            .timeout(60.seconds())
            .ensure_successful()
            .await
            .map_err(|error| Error::Framework(error.into()))?;
        let final_url = response.url().to_string();
        let html = response.text();
        let image = self
            .prepare(&final_url, &html, None)
            .await?
            .image
            .ok_or_else(|| Error::Invalid("page has no OG template".into()))?;
        self.generate(&image.filename).await?;
        Ok(image)
    }

    /// Generate a cached snapshot under a distributed lock. Existing images are never recaptured.
    ///
    /// # Errors
    /// Returns [`Error::NotFound`] for invalid names or absent metadata,
    /// [`Error::RetryAfter`] for lock contention or throttling, and capture,
    /// image validation, cache, or storage errors without storing invalid images.
    pub async fn generate(&self, filename: &str) -> Result<(), Error> {
        let image = self.image(filename)?;
        let lock = cache::lock(
            &format!("og-image:generate:{filename}"),
            self.config.lock_timeout,
        )?;
        lock.get(|| async { Ok(self.generate_locked(&image).await) })
            .await?
            .ok_or(Error::RetryAfter(Duration::from_secs(5)))??;
        Ok(())
    }

    async fn generate_locked(&self, image: &Image) -> Result<(), Error> {
        let disk = storage::disk(&self.config.disk)?;
        if disk.exists(&image.path).await? {
            return Ok(());
        }
        let metadata = self
            .metadata(&image.filename)
            .await?
            .ok_or(Error::NotFound)?;
        if let Some((key, limit)) = &self.config.rate_limit {
            rate_limit::attempt(key, *limit)
                .await?
                .map_err(|e| Error::RetryAfter(e.retry_after().into()))?;
        }
        let bytes = self.capture.capture(&metadata).await?;
        capture::validate_image(&bytes, &metadata.options)?;
        disk.put(&image.path, bytes).await?;
        Ok(())
    }

    /// Queue at most one pending job per filename. Returns whether a job was dispatched.
    ///
    /// # Errors
    /// Returns [`Error::NotFound`] for invalid names or absent metadata, or cache
    /// and dispatch errors. Failed dispatch releases the pending lock.
    pub async fn enqueue(&self, filename: &str) -> Result<bool, Error> {
        if self.metadata(filename).await?.is_none() {
            return Err(Error::NotFound);
        }
        let lock = cache::lock(&Self::pending_key(filename), self.config.metadata_ttl)?;
        if !lock.acquire().await? {
            return Ok(false);
        }
        let job = GenerateOgImageJob {
            filename: filename.into(),
            owner: lock.owner().into(),
        };
        let result = if let Some(dispatch) = &self.hooks.dispatch {
            dispatch(job).await
        } else {
            let mut dispatch = queue::dispatch(job);
            if let Some(connection) = &self.config.queue_connection {
                dispatch = dispatch.on_connection(connection);
            }
            if let Some(queue) = &self.config.queue {
                dispatch = dispatch.on_queue(queue);
            }
            dispatch.await.map(|_| ())
        };
        if let Err(error) = result {
            lock.release().await?;
            return Err(error.into());
        }
        Ok(true)
    }

    /// Stream an existing image from any framework disk, or enqueue and return an uncached fallback.
    /// Unknown or malformed names return 404 and never trigger a capture.
    ///
    /// # Errors
    /// Returns errors from the response hook or [`Self::default_response`].
    pub async fn response(&self, filename: &str) -> Result<Response, Error> {
        if let Some(response) = &self.hooks.response {
            return response(self.clone(), filename.into()).await;
        }
        self.default_response(filename).await
    }

    /// Default serving action, available to custom response hooks without recursion.
    ///
    /// # Errors
    /// Returns storage, cache, dispatch, or HTTP response construction errors.
    /// Missing images return an HTTP response rather than an error.
    pub async fn default_response(&self, filename: &str) -> Result<Response, Error> {
        let Ok(image) = self.image(filename) else {
            return Ok(StatusCode::NOT_FOUND.into_response());
        };
        let disk = storage::disk(&self.config.disk)?;
        match disk.read_stream(&image.path).await {
            Ok(file) => {
                let format = template::filename_format(filename)?;
                let cache_control = if self.config.max_age.is_zero() {
                    "no-store".into()
                } else {
                    format!(
                        "public, max-age={}, immutable",
                        self.config.max_age.as_secs()
                    )
                };
                Ok(Response::builder()
                    .header(header::CONTENT_TYPE, format.mime_type())
                    .header(header::CACHE_CONTROL, cache_control)
                    .header(header::CONTENT_LENGTH, file.metadata.size)
                    .header("x-content-type-options", "nosniff")
                    .body(Body::from_stream(file.stream))?)
            }
            Err(error) if error.is::<storage::NotFound>() => {
                if self.metadata(filename).await?.is_none() {
                    return Ok(StatusCode::NOT_FOUND.into_response());
                }
                self.enqueue(filename).await?;
                let mut response = Response::builder()
                    .status(if self.config.fallback_url.is_some() {
                        StatusCode::FOUND
                    } else {
                        StatusCode::SERVICE_UNAVAILABLE
                    })
                    .header(header::CACHE_CONTROL, "no-store")
                    .header(header::RETRY_AFTER, "60");
                if let Some(url) = &self.config.fallback_url {
                    response = response.header(header::LOCATION, url.as_str());
                }
                Ok(response.body(Body::empty())?)
            }
            Err(error) => Err(error.into()),
        }
    }

    fn image(&self, filename: &str) -> Result<Image, Error> {
        template::filename_format(filename)?;
        let url = self.config.base_url.join(&format!(
            "{}/{filename}",
            self.config.route_prefix.trim_end_matches('/')
        ))?;
        Ok(Image {
            filename: filename.into(),
            url,
            path: format!("{}/{filename}", self.config.path),
        })
    }

    fn metadata_key(filename: &str) -> String {
        format!("og-image:metadata:{filename}")
    }
    pub(crate) fn pending_key(filename: &str) -> String {
        format!("og-image:pending:{filename}")
    }
}

/// Serve a generated image through the configured response action.
/// Register this handler directly when the application owns the route, and use
/// `route!(spatie_og_image::serve_og_image, filename)` (from `laravel::prelude`) for its URL.
///
/// # Errors
/// Returns errors from the configured response action, cache, storage, or dispatch.
pub async fn serve(
    Path(filename): Path<String>,
    service: Inject<OgImage>,
) -> laravel::Result<Response> {
    service.response(&filename).await.map_err(Into::into)
}
