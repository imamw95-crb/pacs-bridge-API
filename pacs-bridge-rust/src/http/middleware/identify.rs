use std::time::Instant;

use laravel::http::{IntoResponse, Next, Request, Response, StatusCode, header, middleware};

use crate::pacs::audit;
use crate::pacs::auth;

/// Middleware global: hitung aktor (sesi/API key), jawab preflight CORS, catat audit request,
/// dan tambahkan header keamanan/CORS seperti `public/index.php` versi PHP.
#[middleware]
pub async fn identify(request: Request, next: Next) -> Response {
    if request.method() == laravel::http::Method::OPTIONS {
        return cors((StatusCode::NO_CONTENT, "").into_response());
    }

    let started = Instant::now();
    let method = request.method().as_str().to_owned();
    let path = request.path().to_owned();
    let query = request.uri().query().unwrap_or("").to_owned();
    let ip = Some(request.ip().to_string());

    let context = auth::context(&request);
    let actor = context.actor(ip);

    let mut http_request = request.into_http();
    http_request.extensions_mut().insert(context);
    let response = next.run(Request::from_http(http_request)).await;

    let status = response.status().as_u16();
    let duration_ms = started.elapsed().as_millis();
    audit::request(&actor, &method, &path, status, duration_ms, &query, None);

    cors(response.with_header("x-content-type-options", "nosniff"))
}

fn cors(response: Response) -> Response {
    response
        .with_header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .with_headers([
            (
                header::ACCESS_CONTROL_ALLOW_HEADERS,
                "Content-Type, X-API-Key",
            ),
            (
                header::ACCESS_CONTROL_ALLOW_METHODS,
                "GET, POST, PUT, DELETE, OPTIONS",
            ),
        ])
}
