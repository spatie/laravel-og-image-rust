use crate::{Capture, ClearOgImages, Config, GenerateOgImages, OgImage};
use spatie_package_tools::Package;

/// Register typed config, native views, commands, a lazy singleton, and optional image routes.
/// Application config and container bindings take precedence over these defaults.
pub fn service_provider(config: Config, capture: impl Into<Capture>) -> Package<Config> {
    let capture = capture.into();
    Package::<Config>::new("og-image")
        .config(move |sections, env| {
            let mut defaults = config.clone();
            defaults.apply_env(env);
            sections.set(defaults);
        })
        .views("og-image", laravel::embed!("resources/views"))
        .command::<ClearOgImages>()
        .command::<GenerateOgImages>()
        .register(move |app| {
            let capture = capture.clone();
            app.singleton(move |app| {
                let capture = capture.clone();
                async move {
                    OgImage::new(app.config().section::<Config>().clone(), capture)
                        .map_err(Into::into)
                }
            });
        })
        .routes(|routing, config| {
            let config = config.section::<Config>();
            if config.register_routes {
                let path = format!("{}/{{filename}}", config.route_prefix.trim_end_matches('/'));
                routing.routes(move |router: &mut laravel::routing::Router| {
                    router.get(&path, crate::service::serve);
                });
            }
        })
        .boot(|app| async move {
            app.resolve::<OgImage>().await?;
            Ok(())
        })
}
