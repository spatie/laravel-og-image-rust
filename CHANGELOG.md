# Changelog

All notable changes to `spatie-laravel-og-image` will be documented in this file.

## 0.1.7 - Unreleased

- Require Package Tools >=0.1.10, <1.0 to keep nested package providers distinct. `service_provider()` now returns `Package<Config>` instead of `Package`.
- Require Laravel Rust >=0.3.0, <1.0 and test 0.3, 0.4 and the latest release.

## 0.1.6 - 2026-12-14

- Update spatie-browsershot to 1.0.2.
- `BrowsershotCapture::configure` and `Error::Browser` now use spatie-browsershot 1.x types. Applications that name these types must update their direct dependency to 1.x.

## 0.1.5 - 2026-12-07

- Require serde_json 1.0.157 or later to address RUSTSEC-2026-0649 and RUSTSEC-2026-0650.

## 0.1.4 - 2026-12-04

- Add an optional `takumi` feature for in-process capture of cached HTML snapshots without Chrome or Cloudflare, contributed by [Julian Schramm](https://github.com/ace-of-aces) in [#12](https://github.com/spatie/laravel-og-image-rust/pull/12).
- Support PNG, JPEG and WebP output, scale and quality options, registered fonts, and origin-restricted stylesheet/font/image loading without redirects.
- Document setup, asset handling, partial CSS support and the lack of JavaScript execution. Default-feature builds retain their existing API and browser backends.
- Select oldest framework dependencies together in compatibility CI and verify release archives with Takumi and SQLite enabled.

## 0.1.3 - 2026-12-03

- Allow Laravel Rust and package-tools releases below 1.0 while retaining the existing minimum versions.
- Add lowest/latest Laravel Rust compatibility checks and refresh the yanked pin-project-lite lockfile dependency.

## 0.1.2

- Preserve generated keys and in-memory defaults in native test applications.
- Test and document application screenshot overrides at `resources/views/vendor/og-image/screenshot.html`, with the embedded view as the fallback.
- Runtime behavior and the public API are unchanged.

## 0.1.1 - 2026-12-01

- Export `serve_og_image` for application-owned routes and handler-based `route!` links.
- Let applications choose their view engine instead of enabling MiniJinja transitively. The bundled `.html` screenshot view needs Laravel's `minijinja` feature in the application.
- Document native `Head::og_image` integration for views and Inertia, with route and head integration coverage.

## 0.1.0

- Split capture backends and image options into focused modules, avoid copying complete snapshots into browser tasks, and enable pedantic Clippy with documented exceptions.
- Preserve typed URL, numeric attribute, serialization, HTTP response, and image decoding errors. Image format and dimension mismatches use `ImageEncoding` and `ImageDimensions`; `Image` now contains `image::ImageError` instead of a string. `Provider` retains only `status` and no longer has a `message` field.
- Return `NotFound` consistently for malformed image filenames, including unsupported extensions.
- Document public failure contracts and organize setup and usage guides as task lists with tested examples.
- Rename the Cargo package to `spatie-laravel-og-image`, retaining `spatie_og_image` imports.
- Add a package-tools native provider with typed environment defaults, views, optional routes, and clear/generate commands.
- Add native view templates, direct image URLs, opt-in HTML middleware, and replaceable fallback, rendering, serving and job-dispatch actions.
- Add configurable generation locks and queue/connection selection, with custom native jobs supported through the standard retry/uniqueness policy.
- Use the framework HTTP client and fakes for Cloudflare, object storage and worker integration coverage.
- OG-image service with template previews, content-hashed rendering snapshots, cached metadata, unique queued generation, and streamed framework storage responses.
- Browsershot capture for local/remote Chrome and built-in Cloudflare Browser Run capture with shared throttling and retryable provider errors.
- Configurable dimensions, formats, fallback redirects, and cache headers.
