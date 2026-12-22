use laravel::axum::extract::Extension;
use laravel::http::Response;
use laravel::prelude::*;

use crate::pacs::Bridge;
use crate::pacs::auth::{self, AuthContext};
use crate::pacs::error::BridgeError;
use crate::pacs::respond;

/// `GET /instances/{id}/jpg`
pub async fn jpg(
    Extension(context): Extension<AuthContext>,
    Params(id): Params<String>,
    request: Request,
) -> Result<Response, BridgeError> {
    auth::require(&context)?;
    ensure_perawat_allowed(&context, &id).await?;
    let query = respond::query_map(&request);
    let quality = respond::query_value(&query, "quality")
        .parse::<u32>()
        .unwrap_or(90)
        .clamp(1, 100);

    let image = Bridge::from_setting_file()
        .studies()
        .image_by_instance(&id, quality)
        .await?;

    Ok(respond::binary(image.content, &image.mime, &image.filename))
}

/// `GET /instances/{id}/png` — PNG satu instance, dengan window/level opsional
/// (`center`, `window`) untuk viewer interaktif.
pub async fn png(
    Extension(context): Extension<AuthContext>,
    Params(id): Params<String>,
    request: Request,
) -> Result<Response, BridgeError> {
    auth::require(&context)?;
    ensure_perawat_allowed(&context, &id).await?;
    let query = respond::query_map(&request);
    let width = respond::query_value(&query, "width")
        .parse::<u32>()
        .ok()
        .map(|value| value.clamp(64, 4096));
    let window = match (
        respond::query_value(&query, "center").parse::<f64>().ok(),
        respond::query_value(&query, "window").parse::<f64>().ok(),
    ) {
        (Some(center), Some(window_width)) => Some((center, window_width)),
        _ => None,
    };

    let image = Bridge::from_setting_file()
        .studies()
        .png_by_instance(&id, width, window)
        .await?;

    Ok(respond::binary(image.content, &image.mime, &image.filename))
}

/// `GET /instances/{id}/pdf` — dokumen ter-encapsulate (mis. laporan EKG PDF).
pub async fn pdf(
    Extension(context): Extension<AuthContext>,
    Params(id): Params<String>,
) -> Result<Response, BridgeError> {
    auth::require(&context)?;
    ensure_perawat_allowed(&context, &id).await?;
    let document = Bridge::from_setting_file()
        .studies()
        .encapsulated_pdf(&id)
        .await?;

    let Some(document) = document else {
        return Err(BridgeError::not_found(
            "PDF_NOT_FOUND",
            "Instance ini tidak memiliki dokumen PDF (mis. laporan EKG).",
        ));
    };

    Ok(respond::binary(
        document.content,
        &document.mime,
        &document.filename,
    ))
}

/// `GET /instances/{id}/file` — file DICOM asli.
pub async fn file(
    Extension(context): Extension<AuthContext>,
    Params(id): Params<String>,
) -> Result<Response, BridgeError> {
    auth::require(&context)?;
    ensure_perawat_allowed(&context, &id).await?;
    let content = Bridge::from_setting_file()
        .studies()
        .dicom_instance(&id)
        .await?;

    Ok(respond::binary(
        content,
        "application/dicom",
        &format!("{id}.dcm"),
    ))
}

/// Perawat hanya boleh membuka instance dari seri USG (dan alat yang diizinkan).
async fn ensure_perawat_allowed(
    context: &AuthContext,
    instance_id: &str,
) -> Result<(), BridgeError> {
    if !context.is_perawat() {
        return Ok(());
    }

    let studies = Bridge::from_setting_file().studies();
    let (modality, station_name) = studies.instance_series_info(instance_id).await?;
    if modality != "US" {
        return Err(BridgeError::forbidden(
            "Peran perawat hanya dapat mengakses hasil USG.",
        ));
    }

    let (aet, station) = crate::pacs::settings::Settings::default().perawat_scope();
    if aet.is_empty() && station.is_empty() {
        return Ok(());
    }

    let by_station = !station.is_empty() && station_name.trim().eq_ignore_ascii_case(station.trim());
    let by_aet = if by_station || aet.is_empty() {
        by_station
    } else {
        studies
            .instance_source_aet(instance_id)
            .await
            .map(|value| value.eq_ignore_ascii_case(&aet))
            .unwrap_or(false)
    };
    if !by_aet {
        let label = if station.is_empty() { aet } else { station };
        return Err(BridgeError::forbidden(format!(
            "Peran perawat hanya dapat mengakses hasil USG dari alat {label}."
        )));
    }

    Ok(())
}
