use laravel::http::middleware::Timeout;
use laravel::prelude::*;

use crate::http::handlers::{
    audit, auth, dashboard, eresume, expertise, fallback, gizi, health, hiv, immunization, instances,
    medication, modalities, prognas_tb, radiologi, satusehat, settings, studies, users, worklists,
};

/// REST API bridge SIMRS <-> Orthanc.
///
/// Group `routes()` dipakai (bukan `api()`) supaya URI tetap tanpa prefiks `/api` dan tanpa CSRF,
/// sama seperti `public/index.php` versi PHP. Otorisasi dihitung middleware `identify` dan
/// diperiksa di tiap handler.
pub fn routes(route: &mut Router) {
    route.get("/", dashboard::show);
    route.get("/dashboard", dashboard::show);
    route.get("/integrasi-satusehat", dashboard::show);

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
    route.get("/studies/{key}/pdf", studies::pdf);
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
    route.get("/instances/{id}/pdf", instances::pdf);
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

    route.get("/satusehat/summary", satusehat::summary);
    route.get("/satusehat/report", satusehat::report);
    route.get("/satusehat/nik-not-found", satusehat::nik_not_found);
    route.get("/satusehat/log", satusehat::log);
    route.get("/satusehat/log/errors", satusehat::log_errors);
    route.get("/satusehat/workers", satusehat::workers);
    route.get("/satusehat/candidates", satusehat::candidates);
    route.post("/satusehat/send", satusehat::send);
    route
        .get("/satusehat/encounters/unsent", satusehat::unsent_encounters)
        .middleware(Timeout::none());
    route
        .post("/satusehat/encounters/resend", satusehat::resend_encounters)
        .middleware(Timeout::none());
    route
        .get("/satusehat/resources/unsent", satusehat::unsent_resources)
        .middleware(Timeout::none());
    route
        .post("/satusehat/resources/resend", satusehat::resend_resources)
        .middleware(Timeout::none());
    route
        .post("/satusehat/resources/generate", satusehat::generate_resources)
        .middleware(Timeout::none());

    route.get("/e-resume", eresume::list);
    route.post("/e-resume/fetch", eresume::fetch);
    route
        .post("/e-resume/sync", eresume::sync_batch)
        .middleware(Timeout::none());
    route.get("/e-resume/{id}", eresume::detail);
    route.post("/e-resume/{id}/detail", eresume::fetch_detail);
    route
        .post("/e-resume/create-encounters", eresume::create_encounters)
        .middleware(Timeout::none());
    route
        .post(
            "/e-resume/{id}/create-encounter",
            eresume::create_encounter,
        )
        .middleware(Timeout::none());
    route
        .post("/e-resume/{id}/sync", eresume::sync)
        .middleware(Timeout::none());

    route.get("/immunization", immunization::list);
    route
        .post("/immunization/fetch", immunization::fetch)
        .middleware(Timeout::none());
    route.get("/immunization/kfa-search", immunization::kfa_search);
    route
        .post("/immunization/resolve-kfa", immunization::resolve_kfa)
        .middleware(Timeout::none());
    route
        .post("/immunization/sync", immunization::sync_batch)
        .middleware(Timeout::none());
    route.get("/immunization/{id}", immunization::detail);
    route.post("/immunization/{id}/kfa", immunization::set_kfa);
    route
        .post("/immunization/{id}/sync", immunization::sync)
        .middleware(Timeout::none());

    route
        .post("/kfa/download", medication::kfa_download)
        .middleware(Timeout::none());
    route
        .post("/kfa/match", medication::kfa_match)
        .middleware(Timeout::none());
    route.get("/medications/kfa-search", medication::kfa_search);
    route.post("/medications/{id}/kfa", medication::set_kfa);
    route.get("/e-resume/{id}/medications", medication::list);
    route
        .post("/e-resume/{id}/medications/fetch", medication::fetch)
        .middleware(Timeout::none());
    route
        .post("/e-resume/{id}/medications/sync", medication::sync)
        .middleware(Timeout::none());
    route
        .post(
            "/e-resume/{id}/medication-statements/fetch",
            medication::fetch_statements,
        )
        .middleware(Timeout::none());
    route
        .post(
            "/e-resume/{id}/medication-statements/sync",
            medication::sync_statements,
        )
        .middleware(Timeout::none());

    route.get("/prognas-tb/registrations", prognas_tb::list);
    route.post("/prognas-tb/registrations", prognas_tb::create);
    route.get("/prognas-tb/registrations/{id}", prognas_tb::detail);
    route.put("/prognas-tb/registrations/{id}", prognas_tb::update);
    route.post("/prognas-tb/registrations/{id}/ktp", prognas_tb::update_ktp);
    route.post("/prognas-tb/registrations/{id}/antihiv", prognas_tb::update_antihiv);
    route.post("/prognas-tb/registrations/{id}/sync", prognas_tb::sync);
    route.get("/prognas-tb/monitoring", prognas_tb::monitoring);
    route.get("/prognas-tb/export", prognas_tb::export);

    route.get("/hiv/registrations", hiv::list);
    route.post("/hiv/fetch", hiv::fetch);
    route.post("/hiv/sync", hiv::sync_batch);
    route.get("/hiv/registrations/{id}", hiv::detail);
    route.post("/hiv/registrations/{id}/sync", hiv::sync);

    route.get("/gizi/orders", gizi::list);
    route.post("/gizi/fetch", gizi::fetch);
    route.post("/gizi/sync", gizi::sync_batch);
    route.get("/gizi/orders/{id}", gizi::detail);
    route.post("/gizi/orders/{id}/sync", gizi::sync);

    route.get("/radiologi/service-requests", radiologi::list);
    route
        .post("/radiologi/sync", radiologi::sync)
        .middleware(Timeout::none());

    route.get("/audit", audit::index);

    route.fallback(fallback::not_found);
}
