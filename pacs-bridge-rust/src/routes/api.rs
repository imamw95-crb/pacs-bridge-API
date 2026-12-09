use laravel::http::middleware::Timeout;
use laravel::prelude::*;

use crate::http::handlers::{
    audit, auth, dashboard, expertise, fallback, health, instances, modalities, settings, studies,
    users, worklists,
};

/// REST API bridge SIMRS <-> Orthanc.
///
/// Group `routes()` dipakai (bukan `api()`) supaya URI tetap tanpa prefiks `/api` dan tanpa CSRF,
/// sama seperti `public/index.php` versi PHP. Otorisasi dihitung middleware `identify` dan
/// diperiksa di tiap handler.
pub fn routes(route: &mut Router) {
    route.get("/", dashboard::show);
    route.get("/dashboard", dashboard::show);

    route.post("/login", auth::login);
    route.post("/logout", auth::logout);
    route.get("/logout", auth::logout);
    route.get("/me", auth::me);

    route.get("/health", health::show);
    route.get("/accession", worklists::next_accession);

    route.get("/worklists", worklists::index);
    route.post("/worklists", worklists::store);
    route.get("/worklists/{key}/status", worklists::status);
    route.get("/worklists/{id}", worklists::show);
    route.put("/worklists/{id}", worklists::update);
    route.delete("/worklists/{id}", worklists::destroy);

    route.get("/studies/recent", studies::recent);
    route.get("/studies", studies::index);
    route.get("/studies/{key}/jpg", studies::jpg);
    route.get("/studies/{key}/png", studies::png);
    route.get("/studies/{key}/images", studies::images);
    // Arsip JPG study CT bisa >30 detik (render + watermark + encode per slice); PHP memakai
    // `set_time_limit(0)` untuk endpoint ini, jadi batas bawaan framework juga dilepas.
    route
        .get("/studies/{key}/zip-jpg", studies::zip_jpg)
        .middleware(Timeout::none());
    route.get("/studies/{key}/zip", studies::zip);
    route.get("/studies/{key}/expertise", expertise::show);
    // Batas bawaan framework 30 detik memutus request yang masih berjalan dengan 503 sebelum
    // model vision selesai (draf AI kerap 1-3 menit). Batas waktu tetap ada di sisi klien:
    // `ollama_timeout` untuk Ollama dan `timeout` untuk render Orthanc.
    route
        .post("/studies/{key}/expertise", expertise::generate)
        .middleware(Timeout::none());

    route.get("/ollama/status", expertise::ollama_status);

    route.get("/instances/{id}/jpg", instances::jpg);
    route.get("/instances/{id}/png", instances::png);
    route.get("/instances/{id}/file", instances::file);

    route.get("/settings", settings::show);
    route.put("/settings", settings::update);
    route.get("/settings/api-key", settings::api_key);
    route.post("/settings/password", settings::password);

    route.get("/users", users::index);
    route.post("/users", users::store);
    route.put("/users/{username}", users::update);
    route.delete("/users/{username}", users::destroy);

    route.get("/modalities", modalities::index);
    route.put("/modalities/{aet}", modalities::register);
    route.post("/modalities/{aet}/echo", modalities::echo);

    route.get("/audit", audit::index);

    route.fallback(fallback::not_found);
}
