---
title: Testing
weight: 6
---

Run these checks from the package directory:

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-targets --all-features
cargo test --locked --doc --all-features
cargo doc --locked --no-deps --all-features
cargo package --list --locked --allow-dirty
```

Also check the default build, without optional backends:

```sh
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
cargo test --locked --doc
```

- Clippy enables both `all` and `pedantic`. Exceptions are local, documented `#[expect(...)]` attributes, not crate-wide suppressions.
- Set `RUSTFLAGS` and `RUSTDOCFLAGS` to `-D warnings`, as CI does. In POSIX shells, prefix commands with `RUSTFLAGS='-D warnings' RUSTDOCFLAGS='-D warnings'`. In PowerShell, set `$env:RUSTFLAGS = '-D warnings'` and `$env:RUSTDOCFLAGS = '-D warnings'` first.

- `cargo package --list` verifies the source inventory, including embedded views.
- Run `cargo package --locked` to verify a registry archive without publishing it.

- README.md and all Markdown pages in docs/ participate in rustdoc tests. A page named after an optional feature, such as `takumi.md`, compiles only with that feature. Setup lines prefixed with `# ` compile and execute but are hidden in rendered rustdoc. Assertions check the examples' results.

Check the minimum supported Rust version:

```sh
rustup toolchain install 1.99.0 --profile minimal
cargo +1.99.0 test --locked --all-targets --all-features
cargo +1.99.0 test --locked --doc --all-features
```

Check security advisories:

```sh
cargo install cargo-audit --locked
cargo audit
```

CI runs stable checks on Linux, macOS and Windows, and the MSRV and audit checks on Linux. An audit requires access to the RustSec advisory database.

- `#[laravel::test]` cases use `storage::fake` for the configured S3 disk, `http::client::fake().prevent_stray_requests()` for Cloudflare and page requests, and `queue::fake` for dispatch. They never contact Cloudflare or object storage.
- Each integration application uses `for_testing(root)` to retain the generated key and in-memory defaults. Add fixture values with `with_env` or `with_envs`; `replace_env` discards those defaults.
- The screenshot view tests render both the embedded wrapper and an application override at `resources/views/vendor/og-image/screenshot.html` through the public service.
- `app.job(...)` executes both supplied jobs and an application-defined job with custom queue/connection options. Job payloads serialize and restore through the framework runner, without a Redis/database worker daemon.
- Local transport fixtures cover HTTP encoding; the optional Chrome test uses a real local disk.
- With the `takumi` feature, `tests/takumi.rs` renders real PNG, JPEG and WebP images at scales 1 to 3, and checks their dimensions and pixels. It loads linked stylesheets, fonts and images through `http::client::fake`, and covers origin, redirect, status and decoding failures. Its font fixture is Space Mono under the SIL Open Font License, in `tests/fixtures/fonts`. Set `OG_IMAGE_OUTPUT` to keep the rendered images.

- Coverage includes provider defaults and overrides, view escaping, direct URLs, previews, fallback precedence, response filtering, commands, throttling, pending-lock release, invalid provider output, cache expiry, and streaming.
- Error tests check malformed filenames, numeric attribute sources, wrong output dimensions, and zero or invalid `Retry-After` headers.
- CI fetches public Git dependencies anonymously, or uses `SPATIE_GITHUB_TOKEN` if configured.

Real Chrome capture is explicit and runs in Linux CI. Run it locally with:

```sh
OG_IMAGE_CHROME=/usr/bin/google-chrome cargo test --locked --test workflow captures_real_chrome -- --ignored
```

Set `OG_IMAGE_OUTPUT` to a directory to retain the generated PNG, JPEG, and WebP images for inspection. This test uses the real Browsershot backend, validates the decoded dimensions, writes files to a real local framework disk, and requests the framework image route. No external assets are used. The regular suite does not require Chrome; rustdoc capture examples that need an application or credentials compile without running those external operations.
