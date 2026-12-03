use laravel::Application;
use laravel::foundation::ApplicationBuilder;

use crate::http::middleware::identify::identify;
use crate::routes;

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_routing(|routing, _| {
            routing.routes(routes::api::routes).health("/up");
        })
        .with_middleware(|middleware, _| {
            // Framework menolak Host yang tidak dikenal (400). Daftar host yang sah bisa diatur
            // lewat env TRUSTED_HOSTS (dipisah koma) — mis. IP bridge + localhost saat verifikasi.
            let hosts: Vec<String> = std::env::var("TRUSTED_HOSTS")
                .unwrap_or_else(|_| "10.4.0.10,localhost,127.0.0.1".to_owned())
                .split(',')
                .map(str::trim)
                .filter(|host| !host.is_empty())
                .map(str::to_owned)
                .collect();

            middleware.trust_hosts(hosts).prepend(identify);
        })
}

pub fn create() -> Application {
    configure().create()
}
