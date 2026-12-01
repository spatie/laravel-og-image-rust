//! Framework integration and cases ported from the component, middleware, action and command suites.
use laravel::{
    Application,
    config::filesystems::S3Disk,
    container::Inject,
    http::client,
    prelude::route,
    queue::{self, Attempt, Queueable, job},
    storage,
    testing::{MakesConsoleRequests, MakesHttpRequests, RunsJobs},
    view::{data, view},
};
use spatie_og_image::{
    BrowsershotCapture, CloudflareCapture, Config, Error, Format, GenerateOgImageForUrlJob,
    GenerateOgImageJob, ImageOptions, OgImage, Template, service_provider,
};
use std::{io::Cursor, time::Duration};

fn config() -> Config {
    let mut config = Config::new("https://application.test").unwrap();
    config.disk = "s3".into();
    config.image = ImageOptions {
        width: 23,
        height: 11,
        scale: 2,
        format: Format::Png,
        quality: None,
    };
    config
}

fn application() -> Application {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| {
            providers.add(service_provider(
                config(),
                CloudflareCapture::new("fixture-account", "fixture-token").unwrap(),
            ));
        })
        .with_config(|config, _| {
            config
                .filesystems
                .add_disk("s3", S3Disk::new("private-fixture", "eu-west-1"));
        })
        .with_views(|views, _| {
            views.namespace("fixture", laravel::embed!("tests/views"));
        })
        .create()
}

fn png() -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    image::RgbImage::from_pixel(46, 22, image::Rgb([128, 20, 30]))
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    bytes.into_inner()
}

async fn image(service: &OgImage) -> spatie_og_image::Image {
    service.prepare("https://application.test/post?draft=8", "<html><head></head><body><template data-og-image><h1>Post</h1></template></body></html>", None).await.unwrap().image.unwrap()
}

#[laravel::test(app = application)]
async fn native_worker_stores_and_streams_fake_object_disk_without_recapturing(app: Application) {
    let disk = storage::fake("s3").unwrap();
    let bytes = png();
    let http = client::fake().prevent_stray_requests().with(
        "api.cloudflare.com/*",
        client::response().body(bytes.clone()),
    );
    let queue = queue::fake();
    let service = laravel::resolve::<OgImage>().await.unwrap();
    let image = image(&service).await;
    let route = route!(spatie_og_image::serve_og_image, &image.filename).unwrap();
    assert_eq!(url::Url::parse(&route).unwrap().path(), image.url.path());
    app.get(image.url.path())
        .await
        .assert_status(503)
        .assert_header("cache-control", "no-store");
    app.get(image.url.path()).await.assert_status(503);
    queue.assert_pushed_times::<GenerateOgImageJob>(1);
    let pushed = queue.pushed::<GenerateOgImageJob>();
    let job = GenerateOgImageJob {
        filename: image.filename.clone(),
        owner: pushed[0].job().owner.clone(),
    };
    app.job(job).await.assert_succeeded();
    disk.assert_contents(&image.path, &bytes).await;
    let response = service.response(&image.filename).await.unwrap();
    assert_eq!(response.status(), 200);
    assert!(!response.headers().contains_key("location"));
    assert_eq!(response.headers()["content-type"], "image/png");
    assert_eq!(
        response.headers()["content-length"],
        bytes.len().to_string()
    );
    assert_eq!(
        laravel::axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap()
            .as_ref(),
        bytes
    );
    service.generate(&image.filename).await.unwrap();
    http.assert_sent_count(1).assert_sent(|request| {
        let body: serde_json::Value = request.json().unwrap();
        request.has_header("authorization", "Bearer fixture-token")
            && body["viewport"] == serde_json::json!({"width":23,"height":11,"deviceScaleFactor":2})
            && body["screenshotOptions"] == serde_json::json!({"type":"png","fullPage":false})
    });
    // The successful worker released uniqueness; metadata can outlive a stored file.
    disk.delete(&image.path).await.unwrap();
    assert!(service.enqueue(&image.filename).await.unwrap());
    queue.assert_pushed_times::<GenerateOgImageJob>(2);
}

fn custom_routes() -> Application {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| {
            let mut config = config();
            config.register_routes = false;
            config.route_prefix = "/cards".into();
            providers.add(service_provider(config, BrowsershotCapture::new()));
        })
        .with_routing(|routing, _| {
            routing.routes(|router: &mut laravel::routing::Router| {
                router.get("/cards/{filename}", spatie_og_image::serve_og_image);
                router.get("/head", social_head);
            });
        })
        .create()
}

async fn social_head(service: Inject<OgImage>) -> laravel::Result<laravel::view::Html> {
    let image = image(&service).await;
    laravel::head::merge(laravel::head::Head::new().og_image(image.url.as_str()));
    Ok(laravel::view::Html::raw(format!(
        "<html><head>{}</head><body>spatie.be</body></html>",
        laravel::head::render()?.into_string()
    )))
}

#[laravel::test(app = custom_routes)]
async fn application_owned_route_uses_public_handler_and_native_head(app: Application) {
    let disk = storage::fake("s3").unwrap();
    let http = client::fake().prevent_stray_requests();
    let queue = queue::fake();
    let service = laravel::resolve::<OgImage>().await.unwrap();
    let image = image(&service).await;
    let route = route!(spatie_og_image::serve_og_image, filename = &image.filename).unwrap();
    assert_eq!(url::Url::parse(&route).unwrap().path(), image.url.path());
    assert!(image.url.path().starts_with("/cards/"));
    disk.put(&image.path, png()).await.unwrap();
    app.get(image.url.path())
        .await
        .assert_ok()
        .assert_header("content-type", "image/png");
    app.get(format!("/og-image/{}", image.filename))
        .await
        .assert_not_found();
    app.get("/head")
        .await
        .assert_ok()
        .assert_head()
        .meta("og:image", image.url.as_str());
    queue.assert_nothing_pushed();
    http.assert_nothing_sent();
}

#[laravel::test(app = application)]
async fn cloudflare_limits_release_native_jobs_and_preserve_pending_lock(app: Application) {
    let disk = storage::fake("s3").unwrap();
    let service = laravel::resolve::<OgImage>().await.unwrap();
    for (status, body, retry, seconds) in [
        (429, "rate limit exceeded", "73", 73),
        (429, "rate limit exceeded", "0", 1),
        (429, "rate limit exceeded", "invalid", 60),
        (400, "{\"errors\":[{\"code\":2001}]}", "", 60),
        (400, "time limit exceeded", "", 3600),
        (503, "unavailable", "", 60),
    ] {
        let http = client::fake().prevent_stray_requests().with(
            "api.cloudflare.com/*",
            client::response()
                .status(status)
                .body(body)
                .header("retry-after", retry),
        );
        let queue = queue::fake();
        let image = service
            .prepare(
                "https://application.test/retry",
                &Template::new(format!("<h1>{status}-{seconds}</h1>"))
                    .render()
                    .unwrap(),
                None,
            )
            .await
            .unwrap()
            .image
            .unwrap();
        service.enqueue(&image.filename).await.unwrap();
        let pushed = queue.pushed::<GenerateOgImageJob>();
        app.job(GenerateOgImageJob {
            filename: image.filename.clone(),
            owner: pushed[0].job().owner.clone(),
        })
        .await
        .assert_released_after(Duration::from_secs(seconds));
        assert!(!service.enqueue(&image.filename).await.unwrap());
        disk.assert_missing(&image.path).await;
        http.assert_sent_count(1);
    }
}

#[laravel::test(app = application)]
async fn url_job_uses_framework_http_and_stores_a_valid_image(app: Application) {
    let disk = storage::fake("s3").unwrap();
    let http = client::fake()
        .prevent_stray_requests()
        .with(
            "application.test/post*",
            "<html><body><template data-og-image><h1>URL job</h1></template></body></html>",
        )
        .with("api.cloudflare.com/*", client::response().body(png()));
    app.job(GenerateOgImageForUrlJob {
        url: "https://application.test/post?draft=7".into(),
    })
    .await
    .assert_succeeded();
    let service = laravel::resolve::<OgImage>().await.unwrap();
    let generated = service
        .generate_for_url("https://application.test/post?draft=7")
        .await
        .unwrap();
    disk.assert_contents(&generated.path, png()).await;
    http.assert_sent_count(3); // Two page fetches, one capture.
}

#[laravel::test(app = application)]
async fn invalid_provider_output_and_permanent_errors_never_populate_disk(_app: Application) {
    let disk = storage::fake("s3").unwrap();
    let service = laravel::resolve::<OgImage>().await.unwrap();
    let image = image(&service).await;
    for (status, bytes) in [
        (401, b"reflected fixture-token".to_vec()),
        (200, b"not an image".to_vec()),
        (200, png()[..33].to_vec()),
    ] {
        let http = client::fake().prevent_stray_requests().with(
            "api.cloudflare.com/*",
            client::response().status(status).body(bytes),
        );
        let error = service.generate(&image.filename).await.unwrap_err();
        assert!(matches!(
            error,
            Error::Provider { status: 401 } | Error::Image(_) | Error::ImageEncoding { .. }
        ));
        assert!(!error.to_string().contains("fixture-token"));
        disk.assert_missing(&image.path).await;
        http.assert_sent_count(1);
    }
}

#[laravel::test(app = application)]
async fn wrong_image_dimensions_report_expected_and_actual_sizes_without_storing(
    _app: Application,
) {
    let disk = storage::fake("s3").unwrap();
    let service = laravel::resolve::<OgImage>().await.unwrap();
    let template = Template::new("<h1>Different size</h1>")
        .options(ImageOptions {
            width: 31,
            height: 17,
            ..config().image
        })
        .render()
        .unwrap();
    let image = service
        .prepare("https://application.test/post", &template, None)
        .await
        .unwrap()
        .image
        .unwrap();
    let http = client::fake()
        .prevent_stray_requests()
        .with("api.cloudflare.com/*", client::response().body(png()));

    assert!(matches!(
        service.generate(&image.filename).await.unwrap_err(),
        Error::ImageDimensions {
            expected: (62, 34),
            actual: (46, 22)
        }
    ));
    disk.assert_missing(&image.path).await;
    http.assert_sent_count(1);
}

#[laravel::test(app = application)]
async fn malformed_filenames_are_not_found_without_capture_or_dispatch(_app: Application) {
    let http = client::fake().prevent_stray_requests();
    let queue = queue::fake();
    let service = laravel::resolve::<OgImage>().await.unwrap();
    for filename in ["../image.png".to_owned(), format!("{}.gif", "a".repeat(64))] {
        assert!(matches!(
            service.metadata(&filename).await.unwrap_err(),
            Error::NotFound
        ));
        assert!(matches!(
            service.enqueue(&filename).await.unwrap_err(),
            Error::NotFound
        ));
        assert!(matches!(
            service.generate(&filename).await.unwrap_err(),
            Error::NotFound
        ));
        assert_eq!(service.response(&filename).await.unwrap().status(), 404);
    }
    queue.assert_nothing_pushed();
    http.assert_nothing_sent();
}

#[laravel::test(app = application)]
async fn malformed_template_attributes_preserve_the_parsing_error(_app: Application) {
    use std::error::Error as _;

    let service = laravel::resolve::<OgImage>().await.unwrap();
    let error = service
        .prepare(
            "https://application.test/post",
            "<template data-og-image data-og-width='wide'>Card</template>",
            None,
        )
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        Error::Attribute {
            attribute: "data-og-width",
            ..
        }
    ));
    assert!(error.source().unwrap().is::<std::num::ParseIntError>());
}

#[laravel::test(app = application)]
async fn view_output_is_escaped_once_and_direct_urls_do_not_generate_metadata(_app: Application) {
    let queue = queue::fake();
    let service = laravel::resolve::<OgImage>().await.unwrap();
    let template = Template::view(view(
        "fixture::post",
        data! { title => "{{ untouched }} @each <script>" },
    ))
    .unwrap();
    let rendered = template.render().unwrap();
    assert!(rendered.contains("{{ untouched }} @each &lt;script&gt;"));
    let page = service
        .prepare("https://application.test/post", &rendered, None)
        .await
        .unwrap();
    let metadata = service
        .metadata(&page.image.unwrap().filename)
        .await
        .unwrap()
        .unwrap();
    assert!(
        metadata
            .html
            .contains("{{ untouched }} @each &lt;script&gt;")
    );
    let direct = Template::url("https://cdn.test/card.png?a=1&b=%22quoted%22")
        .unwrap()
        .render()
        .unwrap();
    let page = service
        .prepare("https://application.test/post", &direct, Some(&template))
        .await
        .unwrap();
    assert!(page.image.is_none());
    assert!(
        page.html
            .contains("https://cdn.test/card.png?a=1&amp;b=%22quoted%22")
    );
    assert_eq!(page.html.matches("property=\"og:image\"").count(), 1);
    queue.assert_nothing_pushed();
}

#[laravel::test]
async fn screenshot_view_uses_application_vendor_override_and_embedded_fallback() {
    for overridden in [false, true] {
        let root = tempfile::tempdir().unwrap();
        if overridden {
            let views = root.path().join("resources/views/vendor/og-image");
            std::fs::create_dir_all(&views).unwrap();
            std::fs::write(
                views.join("screenshot.html"),
                "<html><body data-application='{{ width }}x{{ height }}'>{{ content | safe }}</body></html>",
            )
            .unwrap();
        }
        let app = Application::configure()
            .for_testing(root.path())
            .with_providers(|providers| {
                providers.add(service_provider(config(), BrowsershotCapture::new()));
            })
            .create();
        app.scope(async || {
            let service = laravel::resolve::<OgImage>().await.unwrap();
            let page = service
                .prepare(
                    "https://application.test/post?ogimage",
                    "<template data-og-image><h1>Application card</h1></template>",
                    None,
                )
                .await
                .unwrap();
            assert!(page.html.contains("<h1>Application card</h1>"));
            if overridden {
                assert!(page.html.contains("data-application='23x11'"));
                assert!(!page.html.contains("<base"));
            } else {
                assert!(
                    page.html
                        .contains("<base href=\"https://application.test/post")
                );
                assert!(page.html.contains("width:23px;height:11px"));
            }
        })
        .await;
    }
}

#[laravel::test(app = application)]
async fn clear_command_uses_configured_disk_and_preserves_other_directories(app: Application) {
    let disk = storage::fake("s3").unwrap();
    disk.put("og-images/one.png", "one").await.unwrap();
    disk.put("og-images/two.jpeg", "two").await.unwrap();
    disk.put("uploads/keep.png", "keep").await.unwrap();
    disk.put("og-images/nested/keep.png", "nested")
        .await
        .unwrap();
    app.command("og-image:clear")
        .await
        .assert_successful()
        .assert_error_output_contains("Deleted 2 OG image(s).");
    disk.assert_missing("og-images/one.png").await;
    disk.assert_missing("og-images/two.jpeg").await;
    disk.assert_exists("uploads/keep.png").await;
    disk.assert_exists("og-images/nested/keep.png").await;
    app.command("og-image:clear")
        .await
        .assert_successful()
        .assert_error_output_contains("No OG images found.");
}

#[laravel::test(app = application)]
async fn generate_command_continues_after_failures_and_reports_exit_status(app: Application) {
    let _disk = storage::fake("s3").unwrap();
    let http = client::fake()
        .prevent_stray_requests()
        .with(
            "application.test/missing",
            "<html><body>No template</body></html>",
        )
        .with(
            "application.test/good",
            "<template data-og-image><h1>Good</h1></template>",
        )
        .with("api.cloudflare.com/*", client::response().body(png()));
    app.command("og-image:generate https://application.test/missing https://application.test/good")
        .await
        .assert_exit_code(1)
        .assert_error_output_contains("1/2 OG image(s) generated.");
    app.command("og-image:generate https://application.test/good")
        .await
        .assert_successful()
        .assert_error_output_contains("1/1 OG image(s) generated.");
    http.assert_sent_count(4);
}

#[derive(Debug, Queueable)]
struct CustomGeneration {
    filename: String,
    owner: String,
}

#[job(name = "application.custom-og-generation", queue = "cards", timeout = 90.seconds())]
impl CustomGeneration {
    async fn handle(self, service: Inject<OgImage>, attempt: &Attempt) -> laravel::Result<()> {
        GenerateOgImageJob {
            filename: self.filename,
            owner: self.owner,
        }
        .run(&service, attempt)
        .await
    }
    async fn failed(self) -> laravel::Result<()> {
        GenerateOgImageJob {
            filename: self.filename,
            owner: self.owner,
        }
        .release_pending()
        .await
    }
}

#[laravel::test(app = application)]
async fn custom_native_job_is_dispatched_with_its_queue_and_connection_and_executes(
    app: Application,
) {
    let disk = storage::fake("s3").unwrap();
    let http = client::fake()
        .prevent_stray_requests()
        .with("api.cloudflare.com/*", client::response().body(png()));
    let queue = queue::fake();
    let service = OgImage::new(
        config(),
        CloudflareCapture::new("fixture-account", "fixture-token").unwrap(),
    )
    .unwrap()
    .dispatch_using(|job| async move {
        CustomGeneration {
            filename: job.filename,
            owner: job.owner,
        }
        .dispatch()
        .on_connection("sync")
        .on_queue("custom-cards")
        .await?;
        Ok(())
    });
    let image = image(&service).await;
    service.enqueue(&image.filename).await.unwrap();
    queue.assert_pushed_times::<CustomGeneration>(1);
    queue.assert_not_pushed::<GenerateOgImageJob>();
    let pushed = queue.pushed::<CustomGeneration>();
    assert_eq!(pushed[0].connection(), "sync");
    assert_eq!(pushed[0].queue(), "custom-cards");
    app.job(CustomGeneration {
        filename: pushed[0].job().filename.clone(),
        owner: pushed[0].job().owner.clone(),
    })
    .await
    .assert_succeeded();
    disk.assert_contents(&image.path, png()).await;
    http.assert_sent_count(1);
}

#[laravel::test(app = application)]
async fn failed_dispatch_releases_uniqueness_and_custom_response_action_is_used(_app: Application) {
    use laravel::axum::response::IntoResponse;

    let service = OgImage::new(config(), BrowsershotCapture::new())
        .unwrap()
        .dispatch_using(|_| async { Err(laravel::abort_with(503, "queue unavailable")) })
        .response_using(|_, _| async { Ok(laravel::axum::http::StatusCode::GONE.into_response()) });
    let image = image(&service).await;
    for _ in 0..2 {
        assert!(
            service
                .enqueue(&image.filename)
                .await
                .unwrap_err()
                .to_string()
                .contains("queue unavailable")
        );
    }
    assert_eq!(
        service.response(&image.filename).await.unwrap().status(),
        410
    );
}

#[laravel::test(app = application)]
async fn fallback_and_screenshot_actions_are_replaceable_without_overriding_explicit_templates(
    _app: Application,
) {
    let service = OgImage::new(config(), BrowsershotCapture::new())
        .unwrap()
        .fallback_using(|url| {
            Ok((url.path() != "/skip").then(|| Template::new("<h1>Fallback</h1>")))
        })
        .render_using(|_, _, content, _| {
            Ok(format!(
                "<html><body>Custom wrapper: {content}</body></html>"
            ))
        });
    let fallback = service
        .prepare(
            "https://application.test/default?ogimage",
            "<html><body>Page</body></html>",
            None,
        )
        .await
        .unwrap();
    assert!(fallback.html.contains("Custom wrapper: <h1>Fallback</h1>"));
    let explicit = service
        .prepare(
            "https://application.test/explicit?ogimage",
            &Template::new("<h1>Explicit</h1>").render().unwrap(),
            None,
        )
        .await
        .unwrap();
    assert!(explicit.html.contains("Custom wrapper: <h1>Explicit</h1>"));
    assert!(!explicit.html.contains("Fallback"));
    assert!(
        service
            .prepare(
                "https://application.test/skip",
                "<html><body>Page</body></html>",
                None
            )
            .await
            .unwrap()
            .image
            .is_none()
    );
    assert!(
        service
            .prepare("https://application.test/not-html", "plain text", None)
            .await
            .unwrap()
            .image
            .is_none()
    );
}

#[laravel::test(app = application)]
async fn custom_page_url_is_used_for_preview_metadata_and_asset_resolution(_app: Application) {
    let service = OgImage::new(config(), BrowsershotCapture::new())
        .unwrap()
        .resolve_url_using(|_| Ok("https://renderer.test/canonical?locale=nl".parse().unwrap()));
    let image = image(&service).await;
    let metadata = service.metadata(&image.filename).await.unwrap().unwrap();
    assert_eq!(
        metadata.page_url.as_str(),
        "https://renderer.test/canonical?locale=nl"
    );
    assert_eq!(
        metadata.preview_url.as_str(),
        "https://renderer.test/canonical?locale=nl&ogimage="
    );
    assert!(
        metadata
            .html
            .contains("https://renderer.test/canonical?locale=nl")
    );
}
