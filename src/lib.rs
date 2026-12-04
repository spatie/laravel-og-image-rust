#![doc = include_str!("../README.md")]
#![cfg_attr(docsrs, feature(doc_cfg))]

mod capture;
mod commands;
mod config;
mod error;
mod hooks;
mod jobs;
mod middleware;
mod options;
mod provider;
mod service;
mod template;

#[cfg(feature = "takumi")]
pub use capture::TakumiCapture;
pub use capture::{BrowsershotCapture, Capture, CloudflareCapture};
pub use commands::{ClearOgImages, GenerateOgImages};
pub use config::Config;
pub use error::Error;
pub use jobs::{GenerateOgImageForUrlJob, GenerateOgImageJob};
pub use middleware::RenderOgImage;
pub use options::{Format, ImageOptions};
pub use provider::service_provider;
pub use service::{GenerationMetadata, Image, OgImage, PreparedPage, serve as serve_og_image};
pub use template::Template;

#[cfg(doctest)]
mod guide {
    include!(concat!(env!("OUT_DIR"), "/documentation.rs"));
}
