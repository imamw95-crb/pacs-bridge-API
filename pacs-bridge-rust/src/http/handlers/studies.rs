use laravel::axum::extract::Extension;
use laravel::http::{IntoResponse, Response, Streamed, header};
use laravel::prelude::*;
use laravel::stream::StreamExt;
use serde_json::{Value, json};

use crate::pacs::Bridge;
use crate::pacs::audit;
use crate::pacs::auth::{self, AuthContext};
use crate::pacs::error::BridgeError;
use crate::pacs::respond;
use crate::pacs::settings::Settings;
use crate::pacs::studies::{StudyService, modality_has};

/// `GET /studies/recent` — daftar study terbaru dengan filter tanggal & modalitas.
pub async fn recent(
    Extension(context): Extension<AuthContext>,
    request: Request,
) -> Result<Response, BridgeError> {
    auth::require(&context)?;
    let query = respond::query_map(&request);

    let limit = respond::query_value(&query, "limit")
        .parse::<usize>()
        .unwrap_or(12)
        .clamp(1, 300);

    let default_filter = Settings::default()
        .all()
        .get("study_filter")
        .and_then(Value::as_str)
        .unwrap_or("today")
        .to_owned();

    let mut date_param = respond::query_value(&query, "date");
    if date_param.is_empty() || date_param == "today" {
        date_param = if default_filter == "all" && date_param.is_empty() {
            "all".to_owned()
        } else {
            today_ymd()
        };
    }

    if date_param != "all"
        && !(date_param.len() == 8 && date_param.chars().all(|c| c.is_ascii_digit()))
    {
        return Err(BridgeError::validation(
            "Parameter date harus YYYYMMDD atau \"all\".",
        ));
    }

    let mut modality = respond::query_value(&query, "modality").to_uppercase();
    if modality == "ALL" {
        modality.clear();
    }
    // Perawat hanya boleh melihat hasil USG: parameter modalitas diabaikan.
    if context.is_perawat() {
        modality = "US".to_owned();
    }
    if !modality.is_empty()
        && !((1..=16).contains(&modality.chars().count())
            && modality.chars().all(|c| c.is_ascii_alphanumeric()))
    {
        return Err(BridgeError::validation(
            "Parameter modality harus kode DICOM, mis. US atau DX.",
        ));
    }

    let date = if date_param == "all" {
        None
    } else {
        Some(date_param.clone())
    };

    let mut studies = Bridge::from_setting_file().studies();
    let fetch_limit = if modality.is_empty() { limit } else { 300 };
    let fetched = studies.recent(fetch_limit, date.as_deref()).await?;
    let fetched = studies.attach_modalities(fetched, date.as_deref()).await?;
    let filtered: Vec<Value> = StudyService::filter_by_modality(fetched, &modality)
        .into_iter()
        .take(limit)
        .collect();

    let mut payload = json!({
        "date": date.clone().unwrap_or_else(|| "all".to_owned()),
        "limit": limit,
        "modality": if modality.is_empty() { "all".to_owned() } else { modality.clone() },
        "count": filtered.len(),
        "studies": filtered,
    });

    // Alat dengan jam maju (mis. workstation USG +1 hari) mengirim study bertanggal setelah
    // hari ini, sehingga tidak muncul di filter "Hari ini".
    if let Some(date) = date.as_deref()
        && date == today_ymd()
    {
        let outside = studies.newer_than(date, 24).await?;
        let outside = studies.attach_modalities(outside, None).await?;
        let outside: Vec<Value> = StudyService::filter_by_modality(outside, &modality)
            .into_iter()
            .take(24)
            .collect();
        if !outside.is_empty()
            && let Some(object) = payload.as_object_mut()
        {
            object.insert(
                "outside".to_owned(),
                json!({ "count": outside.len(), "studies": outside }),
            );
        }
    }

    Ok(respond::ok(payload))
}

/// `GET /studies?accession=...|patient_id=...|name=...`
pub async fn index(
    Extension(context): Extension<AuthContext>,
    request: Request,
) -> Result<Response, BridgeError> {
    auth::require(&context)?;
    let query = respond::query_map(&request);
    let accession = respond::query_value(&query, "accession");
    let patient_id = respond::query_value(&query, "patient_id");
    let name = {
        let value = respond::query_value(&query, "name");
        if value.is_empty() {
            respond::query_value(&query, "patient_name")
        } else {
            value
        }
    };

    let mut studies = Bridge::from_setting_file().studies();

    if !accession.is_empty() {
        let found = studies.find_by_accession(&accession).await?;
        let found = studies.attach_modalities(found, None).await?;
        let found = only_allowed(&context, found);

        return Ok(respond::ok(Value::Array(found)));
    }
    if !patient_id.is_empty() {
        let found = studies.find_by_patient_id(&patient_id, 20).await?;
        let found = studies.attach_modalities(found, None).await?;
        let found = only_allowed(&context, found);

        return Ok(respond::ok(Value::Array(found)));
    }
    if !name.is_empty() {
        let found = studies.find_by_patient_name(&name, 50).await?;
        let found = studies.attach_modalities(found, None).await?;
        let found = only_allowed(&context, found);

        return Ok(respond::ok(Value::Array(found)));
    }

    Err(BridgeError::validation(
        "Parameter accession, patient_id, atau name wajib diisi.",
    ))
}

/// `GET /studies/{key}/jpg`
pub async fn jpg(
    Extension(context): Extension<AuthContext>,
    Params(key): Params<String>,
    request: Request,
) -> Result<Response, BridgeError> {
    image_for(context, key, "jpg", request).await
}

/// `GET /studies/{key}/png`
pub async fn png(
    Extension(context): Extension<AuthContext>,
    Params(key): Params<String>,
    request: Request,
) -> Result<Response, BridgeError> {
    image_for(context, key, "png", request).await
}

async fn image_for(
    context: AuthContext,
    key: String,
    format: &str,
    request: Request,
) -> Result<Response, BridgeError> {
    auth::require(&context)?;
    let query = respond::query_map(&request);

    let quality = respond::query_value(&query, "quality")
        .parse::<u32>()
        .unwrap_or(90)
        .clamp(1, 100);
    let width = respond::query_value(&query, "width")
        .parse::<u32>()
        .ok()
        .map(|value| value.max(64));
    let watermark = format == "jpg" && respond::is_truthy(query.get("watermark"));

    if watermark && !crate::pacs::watermark::available() {
        return Err(BridgeError::new(
            503,
            "WATERMARK_UNAVAILABLE",
            "Watermark belum aktif di server (font TTF tidak ditemukan).",
        ));
    }

    let mut studies = Bridge::from_setting_file().studies();
    ensure_us_for_perawat(&context, &mut studies, &key).await?;
    let image = studies
        .image_by_key(&key, format, quality, width, watermark)
        .await?;

    let Some(image) = image else {
        return Err(BridgeError::not_found(
            "IMAGE_NOT_FOUND",
            format!(
                "Gambar untuk study {key} belum tersedia. Pastikan order sudah dikerjakan alat, lalu coba lagi."
            ),
        ));
    };

    Ok(respond::binary(image.content, &image.mime, &image.filename))
}

/// `GET /studies/{key}/images`
pub async fn images(
    Extension(context): Extension<AuthContext>,
    Params(key): Params<String>,
) -> Result<Response, BridgeError> {
    auth::require(&context)?;
    let mut studies = Bridge::from_setting_file().studies();
    let Some(study) = studies.find_one_by_key(&key).await? else {
        return Err(BridgeError::not_found(
            "STUDY_NOT_FOUND",
            format!("Study {key} belum masuk ke PACS. Coba lagi beberapa saat."),
        ));
    };

    let study_id = study
        .get("ID")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    ensure_study_value_allowed(&context, &mut studies, &study).await?;
    let list = studies.image_list(&study_id).await?;
    if list.is_empty() {
        return Err(BridgeError::not_found(
            "IMAGE_NOT_FOUND",
            format!("Study {key} ditemukan, tetapi belum memiliki gambar."),
        ));
    }

    Ok(respond::ok(Value::Array(list)))
}

/// `GET /studies/{key}/zip-jpg`
pub async fn zip_jpg(
    Extension(context): Extension<AuthContext>,
    Params(key): Params<String>,
    request: Request,
) -> Result<Response, BridgeError> {
    auth::require(&context)?;
    let query = respond::query_map(&request);

    let quality = respond::query_value(&query, "quality")
        .parse::<u32>()
        .unwrap_or(90)
        .clamp(1, 100);
    let watermark = !query.contains_key("watermark") || respond::is_truthy(query.get("watermark"));

    if watermark && !crate::pacs::watermark::available() {
        return Err(BridgeError::new(
            503,
            "WATERMARK_UNAVAILABLE",
            "Watermark belum aktif di server (font TTF tidak ditemukan).",
        ));
    }

    let mut studies = Bridge::from_setting_file().studies();
    ensure_us_for_perawat(&context, &mut studies, &key).await?;
    let archive = studies.zip_jpeg_by_key(&key, quality, watermark).await?;

    let Some(archive) = archive else {
        return Err(BridgeError::not_found(
            "IMAGE_NOT_FOUND",
            format!("Study {key} belum memiliki gambar untuk diunduh."),
        ));
    };

    Ok(respond::binary(
        archive.content,
        "application/zip",
        &archive.filename,
    ))
}

/// `GET /studies/{key}/zip` — arsip DICOM dialirkan langsung dari Orthanc (bisa >100 MB).
pub async fn zip(
    Extension(context): Extension<AuthContext>,
    Params(key): Params<String>,
) -> Result<Response, BridgeError> {
    auth::require(&context)?;
    let mut studies = Bridge::from_setting_file().studies();
    let Some(study) = studies.find_one_by_key(&key).await? else {
        return Err(BridgeError::not_found(
            "STUDY_NOT_FOUND",
            format!("Study {key} belum masuk ke PACS. Coba lagi beberapa saat."),
        ));
    };

    let study_id = study
        .get("ID")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    ensure_study_value_allowed(&context, &mut studies, &study).await?;
    let accession = study
        .get("MainDicomTags")
        .and_then(|tags| tags.get("AccessionNumber"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let patient_id = study
        .get("PatientMainDicomTags")
        .and_then(|tags| tags.get("PatientID"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let file_base = if !accession.is_empty() {
        accession
    } else if !patient_id.is_empty() {
        patient_id
    } else {
        &key
    };
    let filename = format!("{file_base}.zip");

    let archive = studies.open_archive(&study_id).await?;
    audit::event(
        &context.actor(None),
        "study.archive",
        Some(&serde_json::Map::from_iter([(
            "accession".to_owned(),
            json!(key),
        )])),
    );

    let content_type = if archive.content_type.is_empty() {
        "application/zip".to_owned()
    } else {
        archive.content_type.clone()
    };

    let chunks = archive
        .response
        .chunks()
        .filter_map(|result| async move { result.ok() });

    let mut response = Streamed::new(chunks)
        .content_type(content_type)
        .with_header(
            header::CONTENT_DISPOSITION,
            format!("inline; filename=\"{filename}\""),
        );

    if let Some(length) = archive.content_length {
        response = response.with_header(header::CONTENT_LENGTH, length.to_string());
    }

    Ok(response.into_response())
}

pub fn today_ymd() -> String {
    let (year, month, day, _, _, _) = audit::local_parts();

    format!("{year:04}{month:02}{day:02}")
}

/// Perawat hanya boleh melihat study dengan modalitas US; staf/API key tidak dibatasi.
fn only_allowed(context: &AuthContext, studies: Vec<Value>) -> Vec<Value> {
    if context.is_perawat() {
        studies
            .into_iter()
            .filter(|study| modality_has(study, "US"))
            .collect()
    } else {
        studies
    }
}

async fn ensure_study_value_allowed(
    context: &AuthContext,
    studies: &mut StudyService,
    study: &Value,
) -> Result<(), BridgeError> {
    if !context.is_perawat() {
        return Ok(());
    }

    let enriched = studies.attach_modalities(vec![study.clone()], None).await?;
    let allowed = enriched
        .first()
        .map(|item| modality_has(item, "US"))
        .unwrap_or(false);
    if !allowed {
        return Err(BridgeError::forbidden(
            "Peran perawat hanya dapat mengakses hasil USG.",
        ));
    }

    Ok(())
}

async fn ensure_us_for_perawat(
    context: &AuthContext,
    studies: &mut StudyService,
    key: &str,
) -> Result<(), BridgeError> {
    if !context.is_perawat() {
        return Ok(());
    }

    if let Some(study) = studies.find_one_by_key(key).await? {
        ensure_study_value_allowed(context, studies, &study).await?;
    }

    Ok(())
}
