---
title: Installation
weight: 3
---

- Use Rust 1.99+, `laravel-rust >=0.3.0, <1.0`, Package Tools `>=0.1.10, <1.0`, and the framework's Tokio runtime.
- Install Chrome for local capture. Remote CDP and Cloudflare capture do not need a local browser.
- Or enable the optional `takumi` feature to render in-process without a browser. See [Rendering with Takumi](takumi.md).
- Enable Laravel's `minijinja` feature in your application for the bundled `.html` screenshot view. The package does not choose a view engine; raw HTML capture and a custom `render_using` action can use another engine.

Install version 0.1.7 from crates.io:

```toml
[dependencies]
spatie-laravel-og-image = "0.1.7"
laravel = { package = "laravel-rust", version = ">=0.3.0, <1.0", default-features = false, features = ["minijinja"] }
```

`service_provider(config, capture)` returns `spatie_package_tools::Package<spatie_og_image::Config>`. The package-owned marker keeps this provider distinct from other nested package providers.

## Upgrading from 0.1.0

Version 0.1.1 no longer enables MiniJinja transitively. Enable Laravel's `minijinja` feature explicitly for the bundled `.html` screenshot view, as shown above. Raw HTML capture and custom rendering actions remain available without it.

Install the native provider once during application setup:

```rust
use laravel::{Application, config::Env};
use spatie_og_image::{service_provider, BrowsershotCapture, Config};

let mut config = Config::new("https://blog.example.test")?;
config.fallback_url = Some("https://blog.example.test/assets/default-card.jpg".parse()?);

let application = Application::configure()
    .replace_env(Env::default())
    .with_providers(move |providers| {
        providers.add(service_provider(config, BrowsershotCapture::new()));
    })
    .create();
# let _ = application;
# Ok::<(), Box<dyn std::error::Error>>(())
```

- The provider registers namespaced `og-image` views, `og-image:clear`, `og-image:generate`, a lazy `OgImage` singleton validated at boot, and `/og-image/{filename}`.
- The default disk/path are `public` / `og-images`. Configure disks using the application's native filesystem configuration.

- Change typed config in `.with_config(...)` using `config.section_mut::<spatie_og_image::Config>()`. Provider defaults run first.
- Bind a customized `OgImage` in `.with_services(...)` to override the provider's singleton.
- Set `register_routes = false` for application-owned route grouping or authentication, then call `service.routes(router)`. Keep image routes outside response-rewriting middleware.

- Add `.middleware(RenderOgImage)` to HTML page routes. It rewrites successful UTF-8 HTML responses with a known body size up to 8 MiB.
- Middleware skips JSON, redirects, streams and encoded responses. It drops stale length and validator headers after rewriting and uses `Config::base_url`, never the incoming Host header.
- Alternatively, call `prepare` explicitly for successful HTML page responses.

## Application-owned image routes

The public `serve_og_image` handler works with Laravel's handler-based URL generation, including the provider's default route:

```rust,no_run
use laravel::prelude::route;

# fn image_url(filename: &str) -> laravel::Result<String> {
let url = route!(spatie_og_image::serve_og_image, filename)?;
# Ok(url)
# }
```

To own the route and its middleware, disable automatic registration and mount that same handler. Keep `route_prefix` equal to the mounted path prefix so URLs returned by `prepare` agree with your route. Keep this endpoint outside `RenderOgImage` middleware. Social crawlers need public access to any image you share.

```rust
use laravel::Application;
use spatie_og_image::{BrowsershotCapture, Config, service_provider, serve_og_image};

let mut config = Config::new("https://spatie.be")?;
config.register_routes = false;
config.route_prefix = "/social-images".into();

let application = Application::configure()
    .with_providers(move |providers| {
        providers.add(service_provider(config, BrowsershotCapture::new()));
    })
    .with_routing(|routing, _| {
        routing.web(|route| {
            route.get("/social-images/{filename}", serve_og_image);
        });
    })
    .create();
# let _ = application;
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Environment

The provider reads these optional environment variables through the framework's `Env`. Invalid typed values stop application startup rather than silently selecting defaults:

- `OG_IMAGE_DISK`, `OG_IMAGE_PATH`, `OG_IMAGE_ROUTE_PREFIX`, `OG_IMAGE_ROUTES`.
- `OG_IMAGE_PREVIEW_PARAMETER`.
- `OG_IMAGE_WIDTH`, `OG_IMAGE_HEIGHT`, `OG_IMAGE_SCALE`, `OG_IMAGE_FORMAT`, `OG_IMAGE_QUALITY`.
- `OG_IMAGE_MAX_AGE`, `OG_IMAGE_METADATA_TTL`, `OG_IMAGE_LOCK_TIMEOUT`, all in seconds.
- `OG_IMAGE_QUEUE_CONNECTION`, `OG_IMAGE_QUEUE`.

- Set the public origin, fallback URL and optional shared limiter in the typed `Config` passed to the provider.
- Read capture credentials through the application's `Env` or secret store, then pass the configured backend to the provider. Do not commit tokens.

## Queue and cache

- Run an asynchronous queue connection and a worker consuming `og-images`. The `sync` connection blocks the image request during capture; `discard` drops the job. Neither is suitable for production generation.
- Use a persistent cache shared by web processes and workers, supporting atomic locks, `add`, and compare-and-swap. Memory cache is for single-process tests.
- Metadata and pending-job uniqueness default to one day. Jobs retry for up to one day, with three ordinary errors and backoffs of 60 seconds, 10 minutes, and one hour. Set `metadata_ttl` to at least one day with the supplied jobs.
- Keep `lock_timeout` longer than your job/capture timeout. It defaults to three minutes; the supplied job times out after two minutes. Lock contention releases the queued job for five seconds instead of blocking a worker.
- A crashed worker's pending lock expires with the configured metadata lifetime.

- To share a Cloudflare quota, use the same cache backend, cache prefix, limiter key, and limit across applications. Each application must use the same account for that key.
