# Generate Open Graph images from HTML templates

Generate Open Graph images from HTML templates using local or remote Chrome, Cloudflare Browser Run, or in-process with [Takumi](https://takumi.kane.tw) behind the optional `takumi` feature. Queue image generation and serve the results through your application.

```rust
use spatie_og_image::{Template, ImageOptions, Format};

let template = Template::new("<h1>A new article</h1>")
    .options(ImageOptions {
        width: 1200,
        height: 630,
        scale: 2,
        format: Format::Png,
        quality: None,
    });

let html = template.render()?;
# assert!(html.contains("data-og-image"));
# Ok::<(), spatie_og_image::Error>(())
```

## Support us

[<img src="https://spatie.be/github-ad-image/laravel-og-image-rust.jpg" width="419px" />](https://spatie.be/github-ad-click/laravel-og-image-rust)

We invest a lot of resources into creating [best in class open source packages](https://spatie.be/open-source). You can support us by [buying one of our paid products](https://spatie.be/open-source/support-us).

We highly appreciate you sending us a postcard from your hometown, mentioning which of our package(s) you are using. You'll find our address on [our contact page](https://spatie.be/about-us). We publish all received postcards on [our virtual postcard wall](https://spatie.be/open-source/postcards).

## Documentation

All documentation is available [on our documentation site](https://spatie.be/docs/laravel-og-image-rust/v1/introduction).

You can install the package with Cargo:

```sh
cargo add spatie-laravel-og-image
```

Register `service_provider(config, capture)` through your application's `with_providers` callback. Enable Laravel's `minijinja` feature for the bundled screenshot view. Override that view at `resources/views/vendor/og-image/screenshot.html`; no package files need to be copied into a deployed binary. See [installation](https://spatie.be/docs/laravel-og-image-rust/v1/installation-and-setup) for the provider, disks and queue setup.

To render without Chrome or Cloudflare, enable Takumi:

```toml
[dependencies]
spatie-laravel-og-image = { version = "0.1.4", features = ["takumi"] }
```

Pass `TakumiCapture::new()` to `service_provider(config, capture)`. Register fonts with `.font(...)` or `@font-face`; Takumi does not use system fonts. It renders server-generated HTML and a subset of CSS, not JavaScript. Assets load only from the page's origin or origins explicitly added with `.allow_origin(...)`, without following redirects. A C compiler is required to build the backend. See [Rendering with Takumi](https://spatie.be/docs/laravel-og-image-rust/v1/takumi) for a complete setup example and limitations.

## Testing

```sh
cargo test --locked --all-targets --all-features
cargo test --locked --doc --all-features
```

## Changelog

Please see [CHANGELOG](CHANGELOG.md) for more information on what has changed recently.

## Contributing

Please see [CONTRIBUTING](CONTRIBUTING.md) for details.

## Security vulnerabilities

Please review [our security policy](SECURITY.md) on how to report security vulnerabilities.

## Credits

- [Freek Van der Herten](https://github.com/freekmurze)
- [All Contributors](https://github.com/spatie/laravel-og-image-rust/graphs/contributors)

## License

The MIT License (MIT). Please see [License File](LICENSE.md) for more information.
