//! Native provider precedence and HTTP middleware behavior.
use laravel::{
    Application,
    http::{Response, client},
    routing::Router,
    testing::MakesHttpRequests,
    view::Html,
};
use spatie_og_image::{
    BrowsershotCapture, Config, GenerateOgImageJob, OgImage, RenderOgImage, Template,
    service_provider,
};

fn application() -> Application {
    Application::configure().for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| { providers.add(service_provider(Config::new("https://application.test").unwrap(), BrowsershotCapture::new())); })
        .with_services(|services| {
            services.singleton(|app| async move {
                Ok(OgImage::new(app.config().section::<Config>().clone(), BrowsershotCapture::new())?
                    .fallback_using(|url| Ok((url.path() != "/plain").then(|| Template::new("<h1>Fallback</h1>")))))
            });
        })
        .with_routing(|routing, _| { routing.routes(|router: &mut Router| {
            router.get("/post", || async { Html::raw("<html><head><style>h1{color:red}</style></head><body><p>Ordinary page</p><template class='card' data-og-image data-og-width='873' data-og-height='419'><h1>Explicit</h1></template></body></html>") }).middleware(RenderOgImage);
            router.get("/fallback", || async { Html::raw("<html><head></head><body>Ordinary page</body></html>") }).middleware(RenderOgImage);
            router.get("/plain", || async { Html::raw("<html><head></head><body>Plain page</body></html>") }).middleware(RenderOgImage);
            router.get("/json", || async { laravel::axum::Json(serde_json::json!({"body": "<body>not html</body>"})) }).middleware(RenderOgImage);
            router.get("/redirect", || async { Response::new("<html><body>redirect</body></html>").with_status(302).with_header("content-type", "text/html") }).middleware(RenderOgImage);
            router.get("/text", || async { "plain text" }).middleware(RenderOgImage);
            router.get("/stream", || async {
                let body = laravel::axum::body::Body::from_stream(futures_util::stream::iter([Ok::<_, std::io::Error>("<html><body>stream</body></html>")]));
                Response::from_http(laravel::axum::response::Response::new(body)).with_header("content-type", "text/html")
            }).middleware(RenderOgImage);
        }); }).create()
}

#[laravel::test(app = application)]
async fn middleware_prepares_pages_and_previews_with_native_view_and_fallback(app: Application) {
    let http = client::fake().prevent_stray_requests();
    let queue = laravel::queue::fake();
    app.get("/post")
        .await
        .assert_ok()
        .assert_see_html("property=\"og:image\"")
        .assert_see_html("<p>Ordinary page</p>");
    let preview = app.get("/post?draft=7&ogimage").await;
    preview
        .assert_ok()
        .assert_see_html("<h1>Explicit</h1>")
        .assert_see_html("h1{color:red}")
        .assert_see_html("width:873px;height:419px")
        .assert_dont_see("Ordinary page")
        .assert_dont_see("Fallback");
    let fallback = app.get("/fallback?ogimage").await;
    fallback
        .assert_ok()
        .assert_see_html("<h1>Fallback</h1>")
        .assert_dont_see("Ordinary page");
    app.get("/plain?ogimage")
        .await
        .assert_ok()
        .assert_dont_see("og:image")
        .assert_see("Plain page");
    queue.assert_not_pushed::<GenerateOgImageJob>();
    http.assert_nothing_sent();
}

#[laravel::test(app = application)]
async fn middleware_leaves_non_html_redirects_and_streams_unmodified(app: Application) {
    for path in ["/json", "/redirect", "/text", "/stream"] {
        app.get(format!("{path}?ogimage"))
            .await
            .assert_dont_see("Fallback")
            .assert_dont_see("data-og-image");
    }
    app.get("/redirect").await.assert_status(302);
    app.get("/stream")
        .await
        .assert_see_html("<html><body>stream</body></html>");
}

#[laravel::test(app = application)]
async fn provider_environment_defaults_yield_to_application_typed_config(_app: Application) {
    let app = Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("OG_IMAGE_WIDTH", "701")
        .with_env("OG_IMAGE_HEIGHT", "357")
        .with_env("OG_IMAGE_FORMAT", "webp")
        .with_env("OG_IMAGE_QUEUE", "environment-cards")
        .with_env("OG_IMAGE_QUEUE_CONNECTION", "sync")
        .with_env("OG_IMAGE_LOCK_TIMEOUT", "211")
        .with_env("OG_IMAGE_ROUTE_PREFIX", "/cards")
        .with_providers(|providers| {
            providers.add(service_provider(
                Config::new("https://application.test").unwrap(),
                BrowsershotCapture::new(),
            ));
        })
        .with_config(|config, _| {
            config.section_mut::<Config>().image.height = 359;
        })
        .create();
    let image = app
        .scope(async || {
            let config = laravel::config();
            let config = config.section::<Config>();
            assert_eq!(config.image.width, 701);
            assert_eq!(config.image.height, 359);
            assert_eq!(config.lock_timeout.as_secs(), 211);
            let service = laravel::resolve::<OgImage>().await.unwrap();
            let image = service
                .prepare(
                    "https://application.test/post",
                    &Template::new("<h1>Configured</h1>").render().unwrap(),
                    None,
                )
                .await
                .unwrap()
                .image
                .unwrap();
            assert!(image.url.path().starts_with("/cards/"));
            assert_eq!(image.filename.rsplit_once('.').unwrap().1, "webp");
            let queue = laravel::queue::fake();
            service.enqueue(&image.filename).await.unwrap();
            let pushed = queue.pushed::<GenerateOgImageJob>();
            assert_eq!(pushed[0].queue(), "environment-cards");
            assert_eq!(pushed[0].connection(), "sync");
            image
        })
        .await;
    let _disk = app
        .scope(async || laravel::storage::fake("public").unwrap())
        .await;
    app.get(image.url.path()).await.assert_status(503);
    app.get(format!("/og-image/{}", image.filename))
        .await
        .assert_not_found();
}

#[laravel::test(app = application)]
async fn routes_can_be_opted_out_for_application_owned_middleware(_app: Application) {
    let app = Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("OG_IMAGE_ROUTES", "false")
        .with_providers(|providers| {
            providers.add(service_provider(
                Config::new("https://application.test").unwrap(),
                BrowsershotCapture::new(),
            ));
        })
        .create();
    let image = app
        .scope(async || {
            laravel::resolve::<OgImage>()
                .await
                .unwrap()
                .prepare(
                    "https://application.test/post",
                    &Template::new("<h1>Private</h1>").render().unwrap(),
                    None,
                )
                .await
                .unwrap()
                .image
                .unwrap()
        })
        .await;
    app.get(image.url.path()).await.assert_not_found();
}
