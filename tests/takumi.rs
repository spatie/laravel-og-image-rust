//! In-process Takumi rendering: output settings, asset loading, origin policy and failures.
#![cfg(feature = "takumi")]

use laravel::{Application, http::client, storage};
use spatie_og_image::{Capture, Config, Error, Format, ImageOptions, OgImage, TakumiCapture};
use std::io::Cursor;

/// Space Mono, latin subset, under the SIL Open Font License (see fixtures/fonts/OFL.txt).
const FONT: &[u8] = include_bytes!("fixtures/fonts/space-mono-400-latin.woff2");
const PAGE: &str = "https://application.test/blog/post";
const YELLOW: [u8; 3] = [253, 224, 71];
const BLUE: [u8; 3] = [29, 78, 216];
const GREEN: [u8; 3] = [22, 163, 74];
const RED: [u8; 3] = [220, 38, 38];

fn application() -> Application {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_views(|views, _| {
            views.namespace("og-image", laravel::embed!("resources/views"));
        })
        .create()
}

fn service(options: ImageOptions, capture: TakumiCapture) -> OgImage {
    let mut config = Config::new("https://application.test").unwrap();
    config.image = options;
    OgImage::new(config, capture).unwrap()
}

fn options(format: Format, scale: u32, quality: Option<u8>) -> ImageOptions {
    ImageOptions {
        width: 200,
        height: 100,
        scale,
        format,
        quality,
    }
}

fn page(head: &str, card: &str) -> String {
    format!(
        "<!doctype html><html><head>{head}</head><body><p>Ordinary page</p><template data-og-image>{card}</template></body></html>"
    )
}

/// A yellow left half, and white text on a blue right half.
fn split_card(font: &str) -> String {
    format!(
        "<div style='display:flex;width:100%;height:100%;background:#1d4ed8'><div style='width:100px;height:100px;background:#fde047'></div><h1 style='margin:0;font:32px {font};color:#ffffff'>OG</h1></div>"
    )
}

fn png(rgb: [u8; 3]) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    image::RgbImage::from_pixel(8, 8, image::Rgb(rgb))
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    bytes.into_inner()
}

/// Render through the public service and return the stored image.
async fn render(service: &OgImage, html: &str) -> Result<image::RgbImage, Error> {
    let bytes = render_bytes(service, PAGE, html).await?;
    Ok(image::load_from_memory(&bytes).unwrap().to_rgb8())
}

/// Render a page at `page_url` and return the encoded image the service stored.
async fn render_bytes(service: &OgImage, page_url: &str, html: &str) -> Result<Vec<u8>, Error> {
    let image = service.prepare(page_url, html, None).await?.image.unwrap();
    let result = service.generate(&image.filename).await;
    let disk = storage::disk("public").unwrap();
    if let Err(error) = result {
        assert!(!disk.exists(&image.path).await.unwrap());
        return Err(error);
    }
    let bytes = disk.get(&image.path).await.unwrap();
    if let Ok(output) = std::env::var("OG_IMAGE_OUTPUT") {
        std::fs::create_dir_all(&output).unwrap();
        std::fs::write(format!("{output}/takumi-{}", image.filename), &bytes).unwrap();
    }
    Ok(bytes.to_vec())
}

fn close(actual: [u8; 3], expected: [u8; 3]) -> bool {
    actual
        .iter()
        .zip(expected)
        .all(|(actual, expected)| actual.abs_diff(expected) <= 12)
}

fn white_pixels(image: &image::RgbImage, from_x: u32) -> usize {
    image
        .enumerate_pixels()
        .filter(|(x, _, pixel)| *x >= from_x && pixel.0.iter().all(|channel| *channel > 200))
        .count()
}

#[laravel::test(app = application)]
async fn renders_requested_dimensions_scale_and_formats(_app: Application) {
    let _disk = storage::fake("public").unwrap();
    let http = client::fake().prevent_stray_requests();
    for (format, scale, quality) in [
        (Format::Png, 1, None),
        (Format::Png, 3, None),
        (Format::Jpeg, 2, None),
        (Format::Jpeg, 1, Some(95)),
        (Format::Webp, 2, Some(90)),
    ] {
        let service = service(
            options(format, scale, quality),
            TakumiCapture::new().font(FONT).unwrap(),
        );
        let image = render(&service, &page("", &split_card("sans-serif")))
            .await
            .unwrap();
        assert_eq!(image.dimensions(), (200 * scale, 100 * scale), "{format:?}");
        let (width, height) = image.dimensions();
        let left = image.get_pixel(4, height / 2).0;
        let right = image.get_pixel(width - 4, height - 4).0;
        if format == Format::Png {
            assert_eq!((left, right), (YELLOW, BLUE));
        } else {
            assert!(close(left, YELLOW) && close(right, BLUE), "{format:?}");
        }
        // The yellow half ends at 100 CSS pixels, whatever the device scale.
        assert!(close(image.get_pixel(100 * scale - 2, 2).0, YELLOW));
        assert!(close(image.get_pixel(100 * scale + 2, 2).0, BLUE));
        assert!(
            white_pixels(&image, 100 * scale) > 20,
            "{format:?} drew no text"
        );
    }
    http.assert_nothing_sent();
}

#[laravel::test(app = application)]
async fn applies_jpeg_and_webp_quality(_app: Application) {
    let _disk = storage::fake("public").unwrap();
    let card = "<div style='width:100%;height:100%;background:linear-gradient(90deg,#1d4ed8,#fde047)'><h1 style='margin:0;font:32px sans-serif;color:#ffffff'>Quality</h1></div>";
    for format in [Format::Jpeg, Format::Webp] {
        let mut sizes = Vec::new();
        for quality in [10, 95] {
            let service = service(
                options(format, 1, Some(quality)),
                TakumiCapture::new().font(FONT).unwrap(),
            );
            sizes.push(
                render_bytes(&service, PAGE, &page("", card))
                    .await
                    .unwrap()
                    .len(),
            );
        }
        assert!(sizes[0] < sizes[1], "{format:?}: {sizes:?}");
    }
}

#[laravel::test(app = application)]
async fn paints_transparent_areas_white_like_a_browser_canvas(_app: Application) {
    let _disk = storage::fake("public").unwrap();
    for format in [Format::Jpeg, Format::Png, Format::Webp] {
        let service = service(
            options(format, 1, None),
            TakumiCapture::new().font(FONT).unwrap(),
        );
        let image = render(
            &service,
            &page(
                "",
                "<h1 style='margin:0;font:32px sans-serif;color:#1d4ed8'>OG</h1>",
            ),
        )
        .await
        .unwrap();
        assert!(
            close(image.get_pixel(196, 96).0, [255, 255, 255]),
            "{format:?}"
        );
        assert!(
            close(image.get_pixel(4, 50).0, [255, 255, 255]),
            "{format:?}"
        );
    }
}

#[laravel::test(app = application)]
async fn falls_back_to_the_next_font_face_source(_app: Application) {
    let _disk = storage::fake("public").unwrap();
    let css = "@font-face { font-family: Fixture; src: url(/missing.woff2) format('woff2'), url(/broken.woff2) format('woff2'), url(/space-mono.woff2) format('woff2') }";
    let http = client::fake()
        .prevent_stray_requests()
        .with("application.test/missing.woff2", 404)
        .with(
            "application.test/broken.woff2",
            client::response().body("not a font"),
        )
        .with(
            "application.test/space-mono.woff2",
            client::response().body(FONT),
        );
    let service = service(options(Format::Png, 1, None), TakumiCapture::new());
    let image = render(
        &service,
        &page(&format!("<style>{css}</style>"), &split_card("Fixture")),
    )
    .await
    .unwrap();
    assert!(
        white_pixels(&image, 100) > 20,
        "the last source was not drawn"
    );
    http.assert_sent_count(3);
}

#[laravel::test(app = application)]
async fn does_not_fetch_fragment_only_references(_app: Application) {
    let _disk = storage::fake("public").unwrap();
    let http = client::fake().prevent_stray_requests();
    let service = service(options(Format::Png, 1, None), TakumiCapture::new());
    // An unresolved mask can hide its element; sample the unmasked background instead.
    let card = "<div style='width:100%;height:100%;background:#1d4ed8 url(#paint)'><div style='width:20px;height:20px;background:#dc2626;mask-image:url(#mask)'></div></div>";
    let image = render(&service, &page("", card)).await.unwrap();
    assert_eq!(image.get_pixel(100, 50).0, BLUE);
    http.assert_nothing_sent();
}

#[laravel::test(app = application)]
async fn loads_linked_stylesheets_fonts_and_images_from_the_page_origin(_app: Application) {
    let _disk = storage::fake("public").unwrap();
    // Font and image URLs in a linked stylesheet resolve against the stylesheet, not the page.
    // A byte order mark must not break the first rule.
    let css = "\u{feff}@font-face { font-family: Fixture; src: url(../fonts/space-mono.woff2) format('woff2') }\n.badge { background-image: url(\"badge.png\") }";
    let http = client::fake()
        .prevent_stray_requests()
        .with(
            "application.test/build/assets/app.css",
            client::response().body(css),
        )
        .with(
            "application.test/build/fonts/space-mono.woff2",
            client::response().body(FONT),
        )
        .with(
            "application.test/build/assets/badge.png",
            client::response().body(png(RED)),
        )
        .with(
            "application.test/blog/images/photo.png",
            client::response().body(png(GREEN)),
        );
    let service = service(options(Format::Png, 1, None), TakumiCapture::new());
    // `images/photo.png` resolves against the page's `<base>`.
    let card = "<div style='display:flex;width:100%;height:100%;background:#1d4ed8'><img src='images/photo.png' style='width:50px;height:50px'><div class='badge' style='width:50px;height:50px;background-size:cover'></div><h1 style='margin:0;font:32px Fixture;color:#ffffff'>OG</h1></div>";
    let image = render(
        &service,
        &page("<link rel='stylesheet' href='/build/assets/app.css'>", card),
    )
    .await
    .unwrap();
    assert_eq!(image.get_pixel(25, 25).0, GREEN);
    assert_eq!(image.get_pixel(75, 25).0, RED);
    assert!(
        white_pixels(&image, 100) > 20,
        "the @font-face font was not drawn"
    );
    http.assert_sent_count(4);
}

#[laravel::test(app = application)]
async fn loads_allowed_origins_and_data_urls_without_other_requests(_app: Application) {
    let _disk = storage::fake("public").unwrap();
    let css = "@font-face { font-family: Fixture; src: url(/files/space-mono.woff2) }";
    let http = client::fake()
        .prevent_stray_requests()
        .with("fonts.example.test/css*", client::response().body(css))
        .with(
            "fonts.example.test/files/space-mono.woff2",
            client::response().body(FONT),
        );
    let capture = TakumiCapture::new()
        .allow_origin("https://fonts.example.test/any/path")
        .unwrap();
    let service = service(options(Format::Png, 1, None), capture);
    let data = format!("data:image/png;base64,{}", base64(&png(GREEN)));
    let card = format!(
        "<div style='display:flex;width:100%;height:100%;background:#1d4ed8'><img src='{data}' style='width:100px;height:100px'><h1 style='margin:0;font:32px Fixture;color:#ffffff'>OG</h1></div>"
    );
    let image = render(
        &service,
        &page(
            "<link rel='stylesheet' href='https://fonts.example.test/css?family=Fixture'>",
            &card,
        ),
    )
    .await
    .unwrap();
    assert_eq!(image.get_pixel(50, 50).0, GREEN);
    assert!(white_pixels(&image, 100) > 20);
    http.assert_sent_count(2);
}

#[laravel::test(app = application)]
async fn loads_data_url_fonts_without_requests(_app: Application) {
    let _disk = storage::fake("public").unwrap();
    let http = client::fake().prevent_stray_requests();
    let service = service(options(Format::Png, 1, None), TakumiCapture::new());
    let head = format!(
        "<style>@font-face {{ font-family: Fixture; src: url(data:font/woff2;base64,{}) }}</style>",
        base64(FONT)
    );
    let image = render(&service, &page(&head, &split_card("Fixture")))
        .await
        .unwrap();
    assert!(
        white_pixels(&image, 100) > 20,
        "the data: URL font was not drawn"
    );
    http.assert_nothing_sent();
}

/// Takumi asks for the redirecting URL only: following it could leave the allowed origins.
/// The client's fakes never follow redirects, so this needs a real server.
#[laravel::test(app = application)]
async fn refuses_to_follow_asset_redirects(_app: Application) {
    let _disk = storage::fake("public").unwrap();
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", server.server_addr());
    let target = png(GREEN);
    let requests = std::thread::spawn(move || {
        let mut paths = Vec::new();
        while let Ok(Some(request)) = server.recv_timeout(std::time::Duration::from_secs(1)) {
            paths.push(request.url().to_owned());
            let response = if request.url() == "/moved.png" {
                tiny_http::Response::from_data(Vec::new())
                    .with_status_code(302)
                    .with_header(tiny_http::Header::from_bytes("Location", "/target.png").unwrap())
            } else {
                tiny_http::Response::from_data(target.clone())
            };
            request.respond(response).unwrap();
        }
        paths
    });
    let service = service(options(Format::Png, 1, None), TakumiCapture::new());
    let card = "<img src='/moved.png' style='width:10px;height:10px'>";
    let error = render_bytes(&service, &format!("{origin}/post"), &page("", card))
        .await
        .unwrap_err();
    assert!(
        matches!(&error, Error::Asset { url, status: 302 } if url.path() == "/moved.png"),
        "{error:?}"
    );
    assert_eq!(requests.join().unwrap(), ["/moved.png"]);
}

#[laravel::test(app = application)]
async fn skips_stylesheets_from_other_origins(_app: Application) {
    let _disk = storage::fake("public").unwrap();
    let http = client::fake().prevent_stray_requests().with(
        "application.test/app.css",
        client::response().body("div { background: #16a34a }"),
    );
    let service = service(options(Format::Png, 1, None), TakumiCapture::new());
    // A different host, and the page's host over another scheme, are other origins.
    let head = "<link rel='stylesheet' href='https://cdn.other.test/banner.css'><link rel='stylesheet' href='/app.css'><link rel='stylesheet' href='http://application.test/app.css'>";
    let card = "<div style='width:100%;height:100%'></div>";
    let image = render(&service, &page(head, card)).await.unwrap();
    assert_eq!(image.get_pixel(100, 50).0, GREEN);
    http.assert_sent_count(1);
}

#[laravel::test(app = application)]
async fn renders_server_html_without_executing_scripts(_app: Application) {
    let _disk = storage::fake("public").unwrap();
    let http = client::fake().prevent_stray_requests();
    let service = service(options(Format::Png, 1, None), TakumiCapture::new());
    let card = "<div id='card' style='width:100%;height:100%;background:#16a34a'></div><script src='https://elsewhere.test/script.js'></script><script>document.getElementById('card').style.background = '#dc2626';</script>";
    let image = render(&service, &page("", card)).await.unwrap();
    assert_eq!(image.get_pixel(100, 50).0, GREEN);
    http.assert_nothing_sent();
}

#[laravel::test(app = application)]
async fn rejects_unsafe_or_failed_assets_without_storing_images(_app: Application) {
    let _disk = storage::fake("public").unwrap();
    let _http = client::fake()
        .prevent_stray_requests()
        .with("application.test/missing.png", 404)
        .with(
            "application.test/moved.png",
            client::response()
                .status(302)
                .header("location", "http://169.254.169.254/latest"),
        )
        .with(
            "application.test/broken.css",
            client::response().body("@font-face { font-family: Broken; src: url(broken.woff2) }"),
        )
        .with(
            "application.test/broken.woff2",
            client::response().body("not a font"),
        );
    let service = service(
        options(Format::Png, 1, None),
        TakumiCapture::new().font(FONT).unwrap(),
    );
    let image = |src: &str| format!("<img src='{src}' style='width:10px;height:10px'>");

    for source in [
        "https://elsewhere.test/a.png",
        "file:///etc/passwd",
        "http://application.test/a.png",
        "https://application.test:8443/a.png",
        "https://user:secret@application.test/a.png",
    ] {
        let error = render(&service, &page("", &image(source)))
            .await
            .unwrap_err();
        assert!(matches!(&error, Error::Invalid(_)), "{source}: {error:?}");
    }

    for (src, expected) in [("/missing.png", 404), ("/moved.png", 302)] {
        let error = render(&service, &page("", &image(src))).await.unwrap_err();
        assert!(
            matches!(&error, Error::Asset { url, status } if *status == expected && url.path() == src),
            "{error:?}"
        );
    }

    let error = render(
        &service,
        &page(
            "<link rel='stylesheet' href='/broken.css'>",
            "<h1 style='font-family:Broken'>Broken font</h1>",
        ),
    )
    .await
    .unwrap_err();
    assert!(matches!(error, Error::Render(_)), "{error:?}");
    assert!(error.to_string().contains("broken.woff2"), "{error}");

    // With no source left to fall back to, the failed download fails the capture.
    let error = render(
        &service,
        &page(
            "<style>@font-face { font-family: Gone; src: url(/missing.png) }</style>",
            "<h1 style='font-family:Gone'>Missing font</h1>",
        ),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(&error, Error::Asset { status: 404, .. }),
        "{error:?}"
    );
}

#[test]
fn validates_fonts_and_origins_and_converts_to_capture() {
    assert!(matches!(
        TakumiCapture::new().font(b"not a font".as_slice()),
        Err(Error::Render(_))
    ));
    assert!(TakumiCapture::new().font(FONT.to_vec()).is_ok());
    for url in [
        "file:///fonts",
        "https://user:secret@cdn.example.test",
        "/relative",
    ] {
        assert!(TakumiCapture::new().allow_origin(url).is_err(), "{url}");
    }
    let capture = TakumiCapture::default()
        .allow_origin("https://cdn.example.test/assets")
        .unwrap();
    assert!(format!("{capture:?}").contains("https://cdn.example.test"));
    assert!(matches!(Capture::from(capture), Capture::Takumi(_)));
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut output = String::new();
    for chunk in bytes.chunks(3) {
        let value = chunk.iter().enumerate().fold(0u32, |value, (index, byte)| {
            value | u32::from(*byte) << (16 - 8 * index)
        });
        for index in 0..4 {
            if index <= chunk.len() {
                output.push(char::from(
                    ALPHABET[(value >> (18 - 6 * index) & 63) as usize],
                ));
            } else {
                output.push('=');
            }
        }
    }
    output
}
