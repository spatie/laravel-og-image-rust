//! Public workflow tests against the real framework, HTTP providers, and optional local Chrome.

use laravel::{
    Application, cache,
    config::filesystems::LocalDisk,
    queue, storage,
    testing::{MakesHttpRequests, RunsJobs},
    time::ToSpan,
};
use spatie_og_image::{
    BrowsershotCapture, Capture, CloudflareCapture, Config, Error, Format,
    GenerateOgImageForUrlJob, GenerateOgImageJob, GenerationMetadata, ImageOptions, OgImage,
    Template,
};
use std::{io::Cursor, sync::mpsc, thread, time::Duration};

fn app(service: &OgImage, directory: &tempfile::TempDir) -> Application {
    let instance = service.clone();
    let routes = service.clone();
    let root = directory.path().to_owned();
    Application::configure()
        .for_testing(directory.path())
        .with_config(move |config, _| {
            config.filesystems.add_disk("public", LocalDisk::new(root));
        })
        .with_services(move |services| {
            services.instance(instance);
        })
        .with_views(|views, _| {
            views.namespace("og-image", laravel::embed!("resources/views"));
        })
        .with_routing(move |routing, _| {
            routing.web(move |router: &mut laravel::routing::Router| {
                routes.routes(router);
            });
        })
        .create()
}

fn config() -> Config {
    Config::new("http://application.test").unwrap()
}
fn service() -> OgImage {
    OgImage::new(config(), BrowsershotCapture::new()).unwrap()
}
fn page(content: &str) -> String {
    format!(
        "<!doctype html><html><head><style>h1{{color:#b91c1c}}</style></head><body><p>Ordinary page</p><template class='card' data-og-image><h1>{content}</h1></template></body></html>"
    )
}

fn png(width: u32, height: u32) -> Vec<u8> {
    let image = image::RgbImage::from_pixel(width, height, image::Rgb([185, 28, 28]));
    let mut bytes = Cursor::new(Vec::new());
    image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    bytes.into_inner()
}

fn fixture(
    status: u16,
    bytes: Vec<u8>,
    retry: Option<u64>,
) -> (
    String,
    mpsc::Receiver<serde_json::Value>,
    thread::JoinHandle<()>,
) {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/capture", server.server_addr());
    let (tx, rx) = mpsc::channel();
    let handle = thread::spawn(move || {
        let mut request = server
            .recv_timeout(Duration::from_secs(10))
            .unwrap()
            .expect("provider was called");
        assert_eq!(request.method(), &tiny_http::Method::Post);
        assert_eq!(request.url(), "/capture");
        assert_eq!(
            request
                .headers()
                .iter()
                .find(|h| h.field.equiv("authorization"))
                .unwrap()
                .value
                .as_str(),
            "Bearer fixture-token"
        );
        let body: serde_json::Value = serde_json::from_reader(request.as_reader()).unwrap();
        tx.send(body).unwrap();
        let mut response = tiny_http::Response::from_data(bytes).with_status_code(status);
        if let Some(seconds) = retry {
            response.add_header(
                tiny_http::Header::from_bytes("Retry-After", seconds.to_string()).unwrap(),
            );
        }
        request.respond(response).unwrap();
    });
    (endpoint, rx, handle)
}

#[test]
fn prepares_stable_previews_and_hashes_render_settings() {
    laravel::testing::__run(async {
        let service = service();
        let directory = tempfile::tempdir().unwrap();
        let app = app(&service, &directory);
        app.scope(async || {
            let prepared = service
                .prepare(
                    "http://application.test/post?draft=7",
                    &page("Escaped &amp; safe"),
                    None,
                )
                .await
                .unwrap();
            let image = prepared.image.unwrap();
            assert!(
                prepared
                    .html
                    .contains(&format!("property=\"og:image\" content=\"{}\"", image.url))
            );
            let metadata = service.metadata(&image.filename).await.unwrap().unwrap();
            assert_eq!(metadata.options, ImageOptions::default());
            assert!(metadata.preview_url.as_str().contains("draft=7&ogimage="));
            assert!(metadata.html.contains("<h1>Escaped &amp; safe</h1>"));
            assert!(!metadata.html.contains("Ordinary page"));
            let preview = service
                .prepare(
                    "http://application.test/post?draft=7&ogimage",
                    &page("Escaped &amp; safe"),
                    None,
                )
                .await
                .unwrap();
            assert_eq!(preview.image.unwrap(), image);
            assert_eq!(preview.html, metadata.html);
            let repeated = service
                .prepare("http://application.test/post?draft=7", &prepared.html, None)
                .await
                .unwrap();
            assert_eq!(repeated.image.unwrap(), image);
            assert_eq!(repeated.html.matches("property=\"og:image\"").count(), 1);
            for changed in [
                page("Different title"),
                page("Escaped &amp; safe").replace("#b91c1c", "#ffffff"),
                page("Escaped &amp; safe")
                    .replace("data-og-image", "data-og-image data-og-width='800'"),
                page("Escaped &amp; safe")
                    .replace("data-og-image", "data-og-image data-og-format='webp'"),
            ] {
                assert_ne!(
                    service
                        .prepare("http://application.test/post?draft=7", &changed, None)
                        .await
                        .unwrap()
                        .image
                        .unwrap()
                        .filename,
                    image.filename
                );
            }
        })
        .await;
    });
}

#[test]
fn template_options_replace_all_defaults_including_quality() {
    laravel::testing::__run(async {
        let mut defaults = config();
        defaults.image.quality = Some(81);
        let service = OgImage::new(defaults, BrowsershotCapture::new()).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let app = app(&service, &directory);
        app.scope(async || {
            let options = ImageOptions {
                width: 873,
                height: 419,
                scale: 1,
                format: Format::Png,
                quality: None,
            };
            let custom = Template::new("<h1>Lossless override</h1>")
                .options(options)
                .render()
                .unwrap();
            let image = service
                .prepare("http://application.test/custom", &custom, None)
                .await
                .unwrap()
                .image
                .unwrap();
            assert_eq!(
                service
                    .metadata(&image.filename)
                    .await
                    .unwrap()
                    .unwrap()
                    .options,
                options
            );
        })
        .await;
    });
}

#[test]
fn fallback_templates_can_be_rediscovered_and_previewed() {
    laravel::testing::__run(async {
        let service = service();
        let directory = tempfile::tempdir().unwrap();
        let app = app(&service, &directory);
        app.scope(async || {
            let plain = "<html><head></head><body>No template</body></html>";
            assert!(
                service
                    .prepare("http://application.test/plain", plain, None)
                    .await
                    .unwrap()
                    .image
                    .is_none()
            );
            let fallback = Template::new("<h1>Default image</h1>");
            let fallback_page = service
                .prepare("http://application.test/plain", plain, Some(&fallback))
                .await
                .unwrap();
            let rediscovered = service
                .prepare("http://application.test/plain", &fallback_page.html, None)
                .await
                .unwrap();
            assert_eq!(fallback_page.image, rediscovered.image);
            assert!(
                service
                    .prepare(
                        "http://application.test/plain?ogimage",
                        plain,
                        Some(&fallback)
                    )
                    .await
                    .unwrap()
                    .html
                    .contains("<h1>Default image</h1>")
            );
            assert!(
                service
                    .prepare(
                        "http://application.test/post",
                        &page("x").replace("data-og-image", "data-og-image data-og-height='0'"),
                        None
                    )
                    .await
                    .is_err()
            );
        })
        .await;
    });
}

#[test]
fn missing_routes_queue_once_then_stream_validated_provider_image() {
    laravel::testing::__run(async {
        let bytes = png(48, 26);
        let (endpoint, requests, server) = fixture(200, bytes.clone(), None);
        let mut config = config();
        config.image = ImageOptions {
            width: 24,
            height: 13,
            scale: 2,
            format: Format::Png,
            quality: None,
        };
        config.fallback_url = Some(
            "http://application.test/static/default.png"
                .parse()
                .unwrap(),
        );
        let service = OgImage::new(
            config,
            CloudflareCapture::at_endpoint(&endpoint, "fixture-token").unwrap(),
        )
        .unwrap();
        let directory = tempfile::tempdir().unwrap();
        let app = app(&service, &directory);
        let (image, job) = app
            .scope(async || {
                let image = service
                    .prepare("http://application.test/post", &page("Queued image"), None)
                    .await
                    .unwrap()
                    .image
                    .unwrap();
                let queue = queue::fake();
                let (a, b) = tokio::join!(
                    service.response(&image.filename),
                    service.response(&image.filename)
                );
                for response in [a.unwrap(), b.unwrap()] {
                    assert_eq!(response.status(), 302);
                    assert_eq!(response.headers()["cache-control"], "no-store");
                    assert_eq!(
                        response.headers()["location"],
                        "http://application.test/static/default.png"
                    );
                }
                queue.assert_pushed_times::<GenerateOgImageJob>(1);
                let pushed = queue.pushed::<GenerateOgImageJob>();
                let job = pushed[0].job();
                (
                    image,
                    GenerateOgImageJob {
                        filename: job.filename.clone(),
                        owner: job.owner.clone(),
                    },
                )
            })
            .await;
        app.job(job).await.assert_succeeded();
        let body = requests.recv().unwrap();
        assert_eq!(
            body["viewport"],
            serde_json::json!({"width":24,"height":13,"deviceScaleFactor":2})
        );
        assert_eq!(
            body["screenshotOptions"],
            serde_json::json!({"type":"png","fullPage":false})
        );
        assert!(body["html"].as_str().unwrap().contains("Queued image"));
        assert!(body.get("url").is_none());
        server.join().unwrap();
        assert_eq!(
            std::fs::read(directory.path().join(&image.path)).unwrap(),
            bytes
        );
        app.get(image.url.path())
            .await
            .assert_ok()
            .assert_header("content-type", "image/png")
            .assert_header("cache-control", "public, max-age=86400, immutable")
            .assert_header("content-length", &bytes.len().to_string());
        app.scope(async || {
            service.generate(&image.filename).await.unwrap();
        })
        .await;
        app.get("/og-image/../../secret.png")
            .await
            .assert_not_found();
        app.get(format!("/og-image/{}.png", "a".repeat(64)))
            .await
            .assert_not_found();
    });
}

#[test]
fn provider_limits_release_jobs_and_keep_uniqueness_until_success() {
    laravel::testing::__run(async {
        for (status, body, retry, seconds) in [
            (429, "rate limit exceeded", Some(73), 73),
            (400, "{\"errors\":[{\"code\": 2001}]}", None, 60),
            (400, "time limit exceeded", None, 3600),
            (503, "unavailable", None, 60),
        ] {
            let (endpoint, requests, server) = fixture(status, body.as_bytes().to_vec(), retry);
            let service = OgImage::new(
                config(),
                CloudflareCapture::at_endpoint(&endpoint, "fixture-token").unwrap(),
            )
            .unwrap();
            let directory = tempfile::tempdir().unwrap();
            let app = app(&service, &directory);
            let job = app
                .scope(async || {
                    let image = service
                        .prepare("http://application.test/post", &page("Retry"), None)
                        .await
                        .unwrap()
                        .image
                        .unwrap();
                    let queue = queue::fake();
                    service.enqueue(&image.filename).await.unwrap();
                    let pushed = queue.pushed::<GenerateOgImageJob>();
                    GenerateOgImageJob {
                        filename: image.filename,
                        owner: pushed[0].job().owner.clone(),
                    }
                })
                .await;
            let filename = job.filename.clone();
            app.job(job)
                .await
                .assert_released_after(Duration::from_secs(seconds));
            requests.recv().unwrap();
            server.join().unwrap();
            app.scope(async || {
                assert!(!service.enqueue(&filename).await.unwrap());
                assert!(
                    !storage::disk("public")
                        .unwrap()
                        .exists(&format!("og-images/{filename}"))
                        .await
                        .unwrap()
                );
            })
            .await;
        }
    });
}

#[test]
fn shared_limiter_covers_url_and_cached_jobs() {
    laravel::testing::__run(async {
        let mut config = config();
        config.rate_limit = Some((
            "screenshots:shared-account".into(),
            laravel::rate_limit::Limit::per(1, 20.seconds()),
        ));
        let service = OgImage::new(config, BrowsershotCapture::new()).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let app = app(&service, &directory);
        app.freeze_time();
        let filename = app
            .scope(async || {
                laravel::rate_limit::attempt(
                    "screenshots:shared-account",
                    laravel::rate_limit::Limit::per(1, 20.seconds()),
                )
                .await
                .unwrap()
                .unwrap();
                service
                    .prepare("http://application.test/post", &page("Shared limit"), None)
                    .await
                    .unwrap()
                    .image
                    .unwrap()
                    .filename
            })
            .await;
        app.job(GenerateOgImageJob {
            filename,
            owner: "not-dispatched".into(),
        })
        .await
        .assert_released_after(20.seconds());
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let url = format!("http://{}/post", server.server_addr());
        let handle = thread::spawn(move || {
            server
                .recv_timeout(Duration::from_secs(10))
                .unwrap()
                .unwrap()
                .respond(tiny_http::Response::from_string(page("URL job")))
                .unwrap();
        });
        app.job(GenerateOgImageForUrlJob { url })
            .await
            .assert_released_after(20.seconds());
        handle.join().unwrap();
    });
}

#[test]
fn rejects_provider_errors_and_invalid_images_without_storing_them() {
    laravel::testing::__run(async {
        for (status, bytes) in [
            (401, b"secret reflected by provider".to_vec()),
            (200, b"not an image".to_vec()),
            (200, png(7, 9)),
            (200, png(2400, 1260)[..33].to_vec()),
        ] {
            let (endpoint, requests, server) = fixture(status, bytes, None);
            let mut config = config();
            config.image.format = Format::Png;
            let service = OgImage::new(
                config,
                CloudflareCapture::at_endpoint(&endpoint, "fixture-token").unwrap(),
            )
            .unwrap();
            let directory = tempfile::tempdir().unwrap();
            let app = app(&service, &directory);
            app.scope(async || {
                let image = service
                    .prepare(
                        "http://application.test/post",
                        &page("Invalid capture"),
                        None,
                    )
                    .await
                    .unwrap()
                    .image
                    .unwrap();
                let error = service.generate(&image.filename).await.unwrap_err();
                assert!(
                    matches!(
                        error,
                        Error::Provider { status: 401 }
                            | Error::Image(_)
                            | Error::ImageEncoding { .. }
                            | Error::ImageDimensions { .. }
                    ),
                    "{error:?}"
                );
                assert!(!error.to_string().contains("secret"));
                assert!(!directory.path().join(&image.path).exists());
            })
            .await;
            requests.recv().unwrap();
            server.join().unwrap();
        }
    });
}

#[test]
fn unknown_metadata_expiry_and_default_fallback_are_uncached() {
    laravel::testing::__run(async {
        let service = service();
        let directory = tempfile::tempdir().unwrap();
        let app = app(&service, &directory);
        app.scope(async || {
            let queue = queue::fake();
            let image = service
                .prepare("http://application.test/post", &page("Temporary"), None)
                .await
                .unwrap()
                .image
                .unwrap();
            let response = service.response(&image.filename).await.unwrap();
            assert_eq!(response.status(), 503);
            assert_eq!(response.headers()["cache-control"], "no-store");
            assert_eq!(response.headers()["retry-after"], "60");
            queue.assert_pushed_times::<GenerateOgImageJob>(1);
            app.travel(2.days());
            assert!(service.metadata(&image.filename).await.unwrap().is_none());
            assert_eq!(
                service.response(&image.filename).await.unwrap().status(),
                404
            );
            cache::forget(&format!("og-image:pending:{}", image.filename))
                .await
                .unwrap();
        })
        .await;
    });
}

#[test]
#[ignore = "requires OG_IMAGE_CHROME pointing to local Chrome"]
#[expect(
    clippy::too_many_lines,
    reason = "one real-browser smoke test covers capture, storage and serving in each encoding"
)]
fn captures_real_chrome_in_all_formats_and_streams_storage() {
    let chrome = std::env::var("OG_IMAGE_CHROME").expect("set OG_IMAGE_CHROME to local Chrome");
    laravel::testing::__run(async {
        for format in [Format::Png, Format::Jpeg, Format::Webp] {
            let mut config = config();
            config.image = ImageOptions {
                width: 640,
                height: 336,
                scale: 2,
                format,
                quality: if format == Format::Png {
                    None
                } else {
                    Some(85)
                },
            };
            let path = chrome.clone();
            let service = OgImage::new(
                config,
                BrowsershotCapture::new().configure(move |b| {
                    b.set_chrome_path(&path)
                        .no_sandbox()
                        .wait_until_network_idle(false)
                }),
            )
            .unwrap();
            let directory = tempfile::tempdir().unwrap();
            let app = app(&service, &directory);
            let html = page("Local Chrome capture").replace("<h1>", "<h1 style='font:700 56px sans-serif;padding:48px;background:#fafaf9;border-top:12px solid #b91c1c;height:336px'>");
            let image = app
                .scope(async || {
                    let image = service
                        .prepare("http://application.test/post", &html, None)
                        .await
                        .unwrap()
                        .image
                        .unwrap();
                    service.generate(&image.filename).await.unwrap();
                    image
                })
                .await;
            let bytes = std::fs::read(directory.path().join(&image.path)).unwrap();
            let decoded = image::load_from_memory(&bytes).unwrap();
            assert_eq!((decoded.width(), decoded.height()), (1280, 672));
            if format == Format::Png {
                let pixels = decoded.to_rgb8();
                assert_eq!(pixels.get_pixel(1, 1).0, [185, 28, 28]);
                assert_eq!(pixels.get_pixel(1200, 600).0, [250, 250, 249]);
            }
            app.get(image.url.path())
                .await
                .assert_ok()
                .assert_header("content-type", format.mime_type());
            if let Ok(output) = std::env::var("OG_IMAGE_OUTPUT") {
                std::fs::create_dir_all(&output).unwrap();
                std::fs::write(format!("{output}/chrome.{}", format.extension()), bytes).unwrap();
            }
            if format == Format::Png {
                let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
                let url = format!("http://{}/default", server.server_addr());
                let fallback = Template::new(
                    "<h1 style='font:700 48px sans-serif;padding:48px;background:#eff6ff;height:336px'>Default image</h1>",
                );
                let prepared = app
                    .scope(async || {
                        service
                            .prepare(
                                &url,
                                "<html><body>Ordinary page</body></html>",
                                Some(&fallback),
                            )
                            .await
                            .unwrap()
                    })
                    .await;
                let expected = prepared.image.unwrap();
                let handle = thread::spawn(move || {
                    server
                        .recv_timeout(Duration::from_secs(10))
                        .unwrap()
                        .unwrap()
                        .respond(tiny_http::Response::from_string(prepared.html))
                        .unwrap();
                });
                let generated = app
                    .scope(async || service.generate_for_url(&url).await.unwrap())
                    .await;
                handle.join().unwrap();
                assert_eq!(generated, expected);
                app.get(generated.url.path())
                    .await
                    .assert_ok()
                    .assert_header("content-type", "image/png");
                let bytes = std::fs::read(directory.path().join(&generated.path)).unwrap();
                let pixels = image::load_from_memory(&bytes).unwrap().to_rgb8();
                assert_eq!(pixels.get_pixel(1200, 600).0, [239, 246, 255]);
                if let Ok(output) = std::env::var("OG_IMAGE_OUTPUT") {
                    std::fs::write(format!("{output}/chrome-fallback.png"), bytes).unwrap();
                }
            }
        }
    });
}

#[test]
fn validates_configuration_and_redacts_cloudflare_credentials() {
    assert!(Config::new("file:///etc/passwd").is_err());
    assert!(CloudflareCapture::new("../account", "fixture-token").is_err());
    assert!(CloudflareCapture::new("account", "").is_err());
    let cloudflare = CloudflareCapture::new("account", "fixture-token").unwrap();
    assert!(!format!("{cloudflare:?}").contains("fixture-token"));
    for options in [
        ImageOptions {
            width: 0,
            ..ImageOptions::default()
        },
        ImageOptions {
            quality: Some(0),
            ..ImageOptions::default()
        },
        ImageOptions {
            format: Format::Png,
            quality: Some(80),
            ..ImageOptions::default()
        },
    ] {
        assert!(options.validate().is_err());
    }
    let _: Capture = cloudflare.into();
    let _: Option<GenerationMetadata> = None;
}
