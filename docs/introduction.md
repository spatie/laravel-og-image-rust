---
title: Introduction
weight: 1
---

Generate Open Graph images from trusted application HTML.

1. Put an inert `Template` in a page and prepare its HTML.
2. Use the resulting image URL in social metadata. The image route streams a stored file, or queues generation and returns an uncached fallback.
3. Add the preview parameter to inspect the template at its configured size, with styles from the page head.

- A SHA-256 hash identifies the cached snapshot, including the page's base URL, head, dimensions, format, scale, and quality. A queued job cannot capture newer HTML under an older URL.
- External assets are not downloaded into the snapshot. Fingerprint stylesheet, font, and image URLs when their contents change.
- The image route never redirects to a storage backend. Both generation job types use the same optional shared screenshot limiter.
- Capture with local or remote Chrome, Cloudflare Browser Run, or, with the optional `takumi` feature, in-process with [Takumi](takumi.md).

Install [`spatie-laravel-og-image` 0.1.4 from crates.io](https://crates.io/crates/spatie-laravel-og-image). Continue with [installation](installation-and-setup.md) and [usage](usage.md).
