use serde_json::{Value, json};

use crate::pacs::error::BridgeError;
use crate::pacs::orthanc::encode;
use crate::pacs::satusehat::SimrsRegistrationRow;
use crate::pacs::ss_http;

const SATUSEHAT_BASE: &str = "https://api-satusehat.kemkes.go.id";

const LOCATION_RAWAT_INAP: &str = "3a1afe88-d9e2-45fc-b23c-ee9d2a2893b8";
const LOCATION_RAWAT_INAP_DISPLAY: &str = "Gedung Rawat Inap RS Mitra Plumbon Patrol";
const LOCATION_RAWAT_JALAN: &str = "34efd6c9-3d86-4747-98c9-a3ee693bafe1";
const LOCATION_RAWAT_JALAN_DISPLAY: &str = "Gedung Rawat Jalan RS Mitra Plumbon Patrol";
const LOCATION_IGD: &str = "8210b723-688b-46ea-ac9e-0a45bc80052d";
const LOCATION_IGD_DISPLAY: &str = "Gedung IGD RS Mitra Plumbon Patrol";

#[derive(Debug, Clone, Default)]
pub struct EncounterPlan {
    pub class_code: String,
    pub class_display: String,
    pub location_id: String,
    pub location_display: String,
    pub unit: String,
}

#[derive(Debug, Clone, Default)]
pub struct EncounterParams {
    pub org_id: String,
    pub regno: String,
    pub patient_ihs: String,
    pub patient_name: String,
    pub practitioner_id: String,
    pub practitioner_name: String,
    pub class_code: String,
    pub class_display: String,
    pub location_id: String,
    pub location_display: String,
    pub start: String,
    pub end: String,
    pub diagnoses: Vec<(String, String)>,
}

#[derive(Debug, Clone, Default)]
pub struct EncounterOutcome {
    pub encounter_id: String,
    pub condition_ids: Vec<String>,
    pub action: String,
    pub status: String,
    pub class_code: String,
    pub location_id: String,
    pub start_iso: String,
    pub end_iso: String,
    pub conditions_created: usize,
}

/// Tentukan class Encounter (IMP/EMER/AMB) dan Location SATUSEHAT dari unit SIMRS.
pub fn plan_for_source(
    tempat_tidur: &str,
    eselon: &str,
    registrations: &[SimrsRegistrationRow],
) -> EncounterPlan {
    let primary = registrations
        .iter()
        .max_by_key(|row| registration_score(row));
    let registration_unit = primary
        .map(|row| format!("{} {}", row.unit, row.kamar))
        .unwrap_or_default();
    let unit_raw = if registration_unit.trim().is_empty() {
        format!("{tempat_tidur} {eselon}")
    } else {
        registration_unit
    };
    let unit = unit_raw.to_uppercase();
    let display_unit = unit_raw.trim().to_owned();

    if unit.contains("IGD")
        || unit.contains("GAWAT DARURAT")
        || unit.contains("EMERGENCY")
        || unit.contains("EMER")
    {
        EncounterPlan {
            class_code: "EMER".to_owned(),
            class_display: "emergency".to_owned(),
            location_id: LOCATION_IGD.to_owned(),
            location_display: LOCATION_IGD_DISPLAY.to_owned(),
            unit: display_unit,
        }
    } else if unit.contains("RANAP")
        || unit.contains("RAWAT INAP")
        || unit.contains("INPATIENT")
        || primary.map(|row| !row.kamar.trim().is_empty()).unwrap_or(false)
        || tempat_tidur.to_uppercase().contains("RANAP")
    {
        EncounterPlan {
            class_code: "IMP".to_owned(),
            class_display: "inpatient encounter".to_owned(),
            location_id: LOCATION_RAWAT_INAP.to_owned(),
            location_display: LOCATION_RAWAT_INAP_DISPLAY.to_owned(),
            unit: display_unit,
        }
    } else {
        EncounterPlan {
            class_code: "AMB".to_owned(),
            class_display: "ambulatory".to_owned(),
            location_id: LOCATION_RAWAT_JALAN.to_owned(),
            location_display: LOCATION_RAWAT_JALAN_DISPLAY.to_owned(),
            unit: display_unit,
        }
    }
}

fn registration_score(row: &SimrsRegistrationRow) -> i32 {
    let unit = format!("{} {}", row.unit, row.kamar).to_uppercase();
    if unit.contains("RANAP") || unit.contains("RAWAT INAP") {
        100
    } else if !row.kamar.trim().is_empty() {
        90
    } else if unit.contains("IGD") || unit.contains("GAWAT DARURAT") {
        60
    } else if unit.contains("RAWAT JALAN") || unit.contains("POLI") {
        20
    } else {
        10
    }
}

/// Ubah tanggal `dd/mm/yyyy` atau `yyyy-mm-dd` menjadi ISO `+07:00`.
pub fn iso_datetime(value: &str, end_of_day: bool) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let date = value
        .split(['T', ' '])
        .next()
        .unwrap_or(value)
        .trim();
    let (year, month, day) = if date.len() >= 10 && date.as_bytes().get(4) == Some(&b'-') {
        let y = date[0..4].parse::<i32>().ok()?;
        let m = date[5..7].parse::<u32>().ok()?;
        let d = date[8..10].parse::<u32>().ok()?;
        (y, m, d)
    } else {
        let mut parts = date.split('/');
        let d = parts.next()?.trim().parse::<u32>().ok()?;
        let m = parts.next()?.trim().parse::<u32>().ok()?;
        let y = parts.next()?.trim().parse::<i32>().ok()?;
        (y, m, d)
    };
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let time = if end_of_day { "23:59:59" } else { "00:00:00" };
    Some(format!("{year:04}-{month:02}-{day:02}T{time}+07:00"))
}

/// Normalisasi kode ICD-10 SIMRS (`P034`/`O631`/`S8221`) menjadi format bertitik (`P03.4`/`O63.1`/`S82.21`).
pub fn normalize_code(value: &str) -> String {
    let raw = value
        .trim()
        .to_uppercase()
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '.')
        .collect::<String>();
    if raw.is_empty() {
        return raw;
    }
    if raw.contains('.') {
        return raw;
    }
    let bytes = raw.as_bytes();
    if raw.len() > 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1].is_ascii_digit()
        && bytes[2].is_ascii_digit()
    {
        format!("{}.{}", &raw[..3], &raw[3..])
    } else {
        raw
    }
}

/// Pisahkan kode gabungan hasil ekspor SIMRS (mis. `S3700S399R508` -> `S37.00`, `S39.9`, `R50.8`).
pub fn split_concatenated_codes(value: &str) -> Vec<String> {
    let raw = value
        .trim()
        .to_uppercase()
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '.')
        .collect::<String>();
    if raw.is_empty() {
        return Vec::new();
    }
    let mut parts: Vec<String> = Vec::new();
    let mut current = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphabetic() && !current.is_empty() {
            parts.push(current);
            current = String::new();
        }
        current.push(ch);
    }
    if !current.is_empty() {
        parts.push(current);
    }
    parts
        .into_iter()
        .map(|part| normalize_code(&part))
        .filter(|code| valid_icd10(&code))
        .collect()
}

pub fn valid_icd10(code: &str) -> bool {
    let code = code.trim();
    let bytes = code.as_bytes();
    if bytes.len() < 3 || bytes.len() > 8 {
        return false;
    }
    if !bytes[0].is_ascii_alphabetic()
        || !bytes[1].is_ascii_digit()
        || !bytes[2].is_ascii_digit()
    {
        return false;
    }
    if bytes.len() == 3 {
        return true;
    }
    if bytes[3] == b'.' {
        return bytes.len() >= 5 && bytes[4..].iter().all(|b| b.is_ascii_alphanumeric());
    }
    false
}

/// Pastikan Encounter + Condition diagnosa ada di SATUSEHAT, lalu finalisasi Encounter.
pub async fn ensure_encounter(
    token: &str,
    params: &EncounterParams,
    dry_run: bool,
) -> Result<EncounterOutcome, BridgeError> {
    if params.patient_ihs.trim().is_empty() {
        return Err(BridgeError::validation(
            "IHS ID Patient kosong — Encounter tidak bisa dibuat.",
        ));
    }
    if params.practitioner_id.trim().is_empty() {
        return Err(BridgeError::validation(
            "Practitioner IHS ID kosong — Encounter tidak bisa dibuat.",
        ));
    }
    if params.start.trim().is_empty() {
        return Err(BridgeError::validation(
            "Tanggal masuk/registrasi kosong — Encounter tidak bisa dibuat.",
        ));
    }
    let start_iso = iso_datetime(&params.start, false)
        .ok_or_else(|| BridgeError::validation("Format tanggal masuk tidak dikenali."))?;
    let end_iso = iso_datetime(&params.end, true)
        .unwrap_or_else(|| iso_datetime(&params.start, true).unwrap_or_else(|| start_iso.clone()));

    let mut diagnoses: Vec<(String, String)> = Vec::new();
    for (code, display) in &params.diagnoses {
        let normalized = normalize_code(code);
        if normalized.is_empty() {
            continue;
        }
        if diagnoses
            .iter()
            .any(|(existing, _)| normalize_code(existing) == normalized)
        {
            continue;
        }
        let display = display.trim();
        diagnoses.push((
            normalized.clone(),
            if display.is_empty() {
                normalized
            } else {
                display.to_owned()
            },
        ));
    }
    if diagnoses.is_empty() {
        return Err(BridgeError::validation(
            "Diagnosa (ICD-10) kosong — Encounter finished wajib memiliki diagnosis.",
        ));
    }

    let existing = find_existing_encounter(
        token,
        &params.patient_ihs,
        &params.regno,
        &params.class_code,
        &start_iso,
    )
    .await?;

    if let Some((encounter_id, status)) = existing {
        let before = find_conditions(token, &encounter_id).await?;
        if dry_run {
            let condition_ids = desired_condition_ids(&diagnoses, &before);
            return Ok(EncounterOutcome {
                encounter_id,
                condition_ids,
                action: "dry-run-existing".to_owned(),
                status,
                class_code: params.class_code.clone(),
                location_id: params.location_id.clone(),
                start_iso,
                end_iso,
                conditions_created: 0,
            });
        }
        let (condition_ids, created) = ensure_conditions(
            token,
            params,
            &encounter_id,
            &diagnoses,
            before,
        )
        .await?;
        let final_status = if status != "finished" {
            finalize_encounter(
                token,
                params,
                &encounter_id,
                &start_iso,
                &end_iso,
                &diagnoses,
                &condition_ids,
            )
            .await?;
            "finished".to_owned()
        } else {
            status.clone()
        };
        return Ok(EncounterOutcome {
            encounter_id,
            condition_ids,
            action: "reused".to_owned(),
            status: final_status,
            class_code: params.class_code.clone(),
            location_id: params.location_id.clone(),
            start_iso,
            end_iso,
            conditions_created: created,
        });
    }

    if dry_run {
        return Ok(EncounterOutcome {
            encounter_id: String::new(),
            condition_ids: Vec::new(),
            action: "dry-run-create".to_owned(),
            status: "planned".to_owned(),
            class_code: params.class_code.clone(),
            location_id: params.location_id.clone(),
            start_iso,
            end_iso,
            conditions_created: 0,
        });
    }

    let encounter_id = create_initial_encounter(token, params, &start_iso).await?;
    let before = find_conditions(token, &encounter_id).await?;
    let (condition_ids, created) =
        ensure_conditions(token, params, &encounter_id, &diagnoses, before).await?;
    finalize_encounter(
        token,
        params,
        &encounter_id,
        &start_iso,
        &end_iso,
        &diagnoses,
        &condition_ids,
    )
    .await?;
    Ok(EncounterOutcome {
        encounter_id,
        condition_ids,
        action: "created".to_owned(),
        status: "finished".to_owned(),
        class_code: params.class_code.clone(),
        location_id: params.location_id.clone(),
        start_iso,
        end_iso,
        conditions_created: created,
    })
}

/// Pastikan Encounter terbuka (`in-progress`) ada tanpa membuat Condition/diagnosis.
/// Dipakai untuk resource yang tidak membawa diagnosis (mis. Immunization dari laporan vaksin).
pub async fn ensure_open_encounter(
    token: &str,
    params: &EncounterParams,
    dry_run: bool,
) -> Result<EncounterOutcome, BridgeError> {
    if params.patient_ihs.trim().is_empty() {
        return Err(BridgeError::validation("IHS ID Patient kosong - Encounter tidak bisa dibuat."));
    }
    if params.practitioner_id.trim().is_empty() {
        return Err(BridgeError::validation("Practitioner IHS ID kosong - Encounter tidak bisa dibuat."));
    }
    if params.start.trim().is_empty() {
        return Err(BridgeError::validation("Tanggal kunjungan kosong - Encounter tidak bisa dibuat."));
    }
    let start_iso = iso_datetime(&params.start, false)
        .ok_or_else(|| BridgeError::validation("Format tanggal kunjungan tidak dikenali."))?;
    let end_iso = iso_datetime(&params.end, true).unwrap_or_else(|| start_iso.clone());
    if let Some((encounter_id, status)) = find_existing_encounter(
        token,
        &params.patient_ihs,
        &params.regno,
        &params.class_code,
        &start_iso,
    )
    .await?
    {
        return Ok(EncounterOutcome {
            encounter_id,
            action: if dry_run { "dry-run-existing" } else { "reused" }.to_owned(),
            status,
            class_code: params.class_code.clone(),
            location_id: params.location_id.clone(),
            start_iso,
            end_iso,
            ..Default::default()
        });
    }
    if dry_run {
        return Ok(EncounterOutcome {
            action: "dry-run-create".to_owned(),
            status: "planned".to_owned(),
            class_code: params.class_code.clone(),
            location_id: params.location_id.clone(),
            start_iso,
            end_iso,
            ..Default::default()
        });
    }
    let encounter_id = create_initial_encounter(token, params, &start_iso).await?;
    Ok(EncounterOutcome {
        encounter_id,
        action: "created".to_owned(),
        status: "in-progress".to_owned(),
        class_code: params.class_code.clone(),
        location_id: params.location_id.clone(),
        start_iso,
        end_iso,
        ..Default::default()
    })
}

/// Pastikan Condition diagnosa ada pada Encounter yang sudah ada (mis. Encounter SIMRS/E-Resume).
pub async fn ensure_conditions_for_encounter(
    token: &str,
    params: &EncounterParams,
    encounter_id: &str,
) -> Result<Vec<String>, BridgeError> {
    let mut diagnoses: Vec<(String, String)> = Vec::new();
    for (code, display) in &params.diagnoses {
        let normalized = normalize_code(code);
        if normalized.is_empty() {
            continue;
        }
        if diagnoses
            .iter()
            .any(|(existing, _)| normalize_code(existing) == normalized)
        {
            continue;
        }
        let display = display.trim();
        diagnoses.push((
            normalized.clone(),
            if display.is_empty() {
                normalized
            } else {
                display.to_owned()
            },
        ));
    }
    if diagnoses.is_empty() {
        return Err(BridgeError::validation(
            "Diagnosa (ICD-10) kosong - Condition tidak bisa dibuat.",
        ));
    }
    let before = find_conditions(token, encounter_id).await?;
    let (ids, _) = ensure_conditions(token, params, encounter_id, &diagnoses, before).await?;
    Ok(ids)
}

fn desired_condition_ids(
    diagnoses: &[(String, String)],
    existing: &[(String, Vec<String>)],
) -> Vec<String> {
    let mut ids = Vec::new();
    for (code, _) in diagnoses {
        let wanted = normalize_code(code);
        if let Some((id, _)) = existing
            .iter()
            .find(|(_, codes)| codes.iter().any(|item| normalize_code(item) == wanted))
            && !ids.contains(id)
        {
            ids.push(id.clone());
        }
    }
    ids
}

async fn ensure_conditions(
    token: &str,
    params: &EncounterParams,
    encounter_id: &str,
    diagnoses: &[(String, String)],
    existing: Vec<(String, Vec<String>)>,
) -> Result<(Vec<String>, usize), BridgeError> {
    let mut ids: Vec<String> = Vec::new();
    let mut created = 0usize;
    for (code, display) in diagnoses {
        let wanted = normalize_code(code);
        let found = existing.iter().find_map(|(id, codes)| {
            codes
                .iter()
                .any(|item| normalize_code(item) == wanted)
                .then_some(id.clone())
        });
        if let Some(id) = found {
            if !ids.contains(&id) {
                ids.push(id);
            }
            continue;
        }
        let id = create_condition(token, params, encounter_id, code, display).await?;
        created += 1;
        ids.push(id);
    }
    Ok((ids, created))
}

async fn find_existing_encounter(
    token: &str,
    patient_ihs: &str,
    regno: &str,
    class_code: &str,
    start_iso: &str,
) -> Result<Option<(String, String)>, BridgeError> {
    let subject = format!("Patient/{}", patient_ihs.trim());
    let url = format!(
        "{SATUSEHAT_BASE}/fhir-r4/v1/Encounter?subject={}&_count=200",
        encode(&subject)
    );
    let value = get_json(token, &url).await?;
    let Some(entries) = value.get("entry").and_then(Value::as_array) else {
        return Ok(None);
    };
    let start_date = &start_iso[..10];
    let regno = regno.trim();
    for entry in entries {
        let Some(resource) = entry.get("resource") else {
            continue;
        };
        let Some(id) = resource
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        else {
            continue;
        };
        let identifier_match = !regno.is_empty()
            && resource
                .get("identifier")
                .and_then(Value::as_array)
                .map(|items| {
                    items.iter().any(|item| {
                        item.get("value")
                            .and_then(Value::as_str)
                            .map(|value| value.trim().eq_ignore_ascii_case(regno))
                            .unwrap_or(false)
                    })
                })
                .unwrap_or(false);
        let class_match = resource
            .get("class")
            .and_then(|class| class.get("code"))
            .and_then(Value::as_str)
            .map(|code| code.eq_ignore_ascii_case(class_code))
            .unwrap_or(false);
        let period_match = resource
            .get("period")
            .and_then(|period| period.get("start"))
            .and_then(Value::as_str)
            .map(|start| start.starts_with(start_date))
            .unwrap_or(false);
        if identifier_match || (class_match && period_match) {
            let status = resource
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            return Ok(Some((id.to_owned(), status)));
        }
    }
    Ok(None)
}

async fn find_conditions(
    token: &str,
    encounter_id: &str,
) -> Result<Vec<(String, Vec<String>)>, BridgeError> {
    let reference = format!("Encounter/{}", encounter_id.trim());
    let url = format!(
        "{SATUSEHAT_BASE}/fhir-r4/v1/Condition?encounter={}&_count=100",
        encode(&reference)
    );
    let value = get_json(token, &url).await?;
    let mut result = Vec::new();
    let entries = value
        .get("entry")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for entry in entries {
        let Some(resource) = entry.get("resource") else {
            continue;
        };
        let Some(id) = resource
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        else {
            continue;
        };
        let mut codes = Vec::new();
        if let Some(codings) = resource
            .get("code")
            .and_then(|code| code.get("coding"))
            .and_then(Value::as_array)
        {
            for coding in codings {
                if let Some(code) = coding.get("code").and_then(Value::as_str) {
                    codes.push(code.to_owned());
                }
            }
        }
        result.push((id.to_owned(), codes));
    }
    Ok(result)
}

async fn create_initial_encounter(
    token: &str,
    params: &EncounterParams,
    start_iso: &str,
) -> Result<String, BridgeError> {
    let org_id = params.org_id.trim();
    let identifier_value = if params.regno.trim().is_empty() {
        params.patient_ihs.trim()
    } else {
        params.regno.trim()
    };
    let payload = json!({
        "resourceType": "Encounter",
        "meta": {
            "profile": ["https://fhir.kemkes.go.id/r4/StructureDefinition/Encounter"],
            "tag": [{"system": "http://sys-ids.kemkes.go.id/organization", "code": org_id}]
        },
        "identifier": [{
            "system": format!("http://sys-ids.kemkes.go.id/encounter/{org_id}"),
            "value": identifier_value
        }],
        "status": "in-progress",
        "class": {
            "system": "http://terminology.hl7.org/CodeSystem/v3-ActCode",
            "code": params.class_code,
            "display": params.class_display
        },
        "subject": {
            "reference": format!("Patient/{}", params.patient_ihs.trim()),
            "display": params.patient_name.trim()
        },
        "participant": [{
            "type": [{
                "coding": [{
                    "system": "http://terminology.hl7.org/CodeSystem/v3-ParticipationType",
                    "code": "ATND",
                    "display": "attender"
                }]
            }],
            "individual": {
                "reference": format!("Practitioner/{}", params.practitioner_id.trim()),
                "display": params.practitioner_name.trim()
            }
        }],
        "period": {"start": start_iso},
        "location": [{
            "location": {
                "reference": format!("Location/{}", params.location_id.trim()),
                "display": params.location_display.trim()
            }
        }],
        "serviceProvider": {"reference": format!("Organization/{org_id}")},
        "statusHistory": [
            {"status": "arrived", "period": {"start": start_iso, "end": start_iso}},
            {"status": "in-progress", "period": {"start": start_iso}}
        ]
    });
    let url = format!("{SATUSEHAT_BASE}/fhir-r4/v1/Encounter");
    let value = send_json("POST", token, &url, &payload).await?;
    let id = value
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            BridgeError::new(
                502,
                "SATUSEHAT_ERROR",
                "Respons SATUSEHAT tidak memuat ID Encounter.",
            )
        })?;
    Ok(id.to_owned())
}

async fn create_condition(
    token: &str,
    params: &EncounterParams,
    encounter_id: &str,
    code: &str,
    display: &str,
) -> Result<String, BridgeError> {
    let org_id = params.org_id.trim();
    let payload = json!({
        "resourceType": "Condition",
        "meta": {
            "profile": ["https://fhir.kemkes.go.id/r4/StructureDefinition/Condition"],
            "tag": [{"system": "http://sys-ids.kemkes.go.id/organization", "code": org_id}]
        },
        "clinicalStatus": {
            "coding": [{
                "system": "http://terminology.hl7.org/CodeSystem/condition-clinical",
                "code": "active",
                "display": "active"
            }]
        },
        "category": [{
            "coding": [{
                "system": "http://terminology.hl7.org/CodeSystem/condition-category",
                "code": "encounter-diagnosis",
                "display": "Encounter Diagnosis"
            }]
        }],
        "code": {
            "coding": [{
                "system": "http://hl7.org/fhir/sid/icd-10",
                "code": code,
                "display": display
            }]
        },
        "subject": {
            "reference": format!("Patient/{}", params.patient_ihs.trim()),
            "display": params.patient_name.trim()
        },
        "encounter": {"reference": format!("Encounter/{encounter_id}")}
    });
    let url = format!("{SATUSEHAT_BASE}/fhir-r4/v1/Condition");
    let value = send_json("POST", token, &url, &payload).await?;
    let id = value
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            BridgeError::new(
                502,
                "SATUSEHAT_ERROR",
                "Respons SATUSEHAT tidak memuat ID Condition.",
            )
        })?;
    Ok(id.to_owned())
}

async fn finalize_encounter(
    token: &str,
    params: &EncounterParams,
    encounter_id: &str,
    start_iso: &str,
    end_iso: &str,
    diagnoses: &[(String, String)],
    condition_ids: &[String],
) -> Result<(), BridgeError> {
    let url = format!(
        "{SATUSEHAT_BASE}/fhir-r4/v1/Encounter/{}",
        encode(encounter_id)
    );
    let mut current = get_json(token, &url).await?;
    let Some(_object) = current.as_object_mut() else {
        return Err(BridgeError::new(
            502,
            "SATUSEHAT_ERROR",
            "Respons Encounter SATUSEHAT bukan JSON object.",
        ));
    };
    current["status"] = json!("finished");
    current["period"] = json!({"start": start_iso, "end": end_iso});
    let mut diagnosis = Vec::new();
    for (index, (_code, display)) in diagnoses.iter().enumerate() {
        let Some(condition_id) = condition_ids.get(index) else {
            continue;
        };
        diagnosis.push(json!({
            "condition": {
                "reference": format!("Condition/{condition_id}"),
                "display": display
            },
            "use": {
                "coding": [{
                    "system": "http://terminology.hl7.org/CodeSystem/diagnosis-role",
                    "code": "DD",
                    "display": "Discharge diagnosis"
                }]
            },
            "rank": index + 1
        }));
    }
    current["diagnosis"] = Value::Array(diagnosis);
    current["statusHistory"] = json!([
        {"status": "arrived", "period": {"start": start_iso, "end": start_iso}},
        {"status": "in-progress", "period": {"start": start_iso, "end": end_iso}},
        {"status": "finished", "period": {"start": end_iso, "end": end_iso}}
    ]);
    let _ = params;
    send_json("PUT", token, &url, &current).await?;
    Ok(())
}

async fn get_json(token: &str, url: &str) -> Result<Value, BridgeError> {
    let headers = vec![
        ("Authorization".to_owned(), format!("Bearer {token}")),
        ("Accept".to_owned(), "application/json".to_owned()),
    ];
    let response = ss_http::request("GET", url, &headers, None, 30)
        .await
        .map_err(|error| {
            BridgeError::new(
                502,
                "SATUSEHAT_CONNECTION",
                format!("Koneksi ke API SatuSehat gagal: {error}"),
            )
        })?;
    let decoded: Value = serde_json::from_str(&response.body).unwrap_or(Value::Null);
    if !(200..300).contains(&response.status) {
        return Err(fhir_error(response.status, &decoded, &response.body));
    }
    Ok(decoded)
}

async fn send_json(
    method: &str,
    token: &str,
    url: &str,
    payload: &Value,
) -> Result<Value, BridgeError> {
    let body = serde_json::to_string(payload)
        .map_err(|error| BridgeError::internal(format!("Gagal encode payload: {error}")))?;
    let headers = vec![
        ("Authorization".to_owned(), format!("Bearer {token}")),
        ("Accept".to_owned(), "application/json".to_owned()),
        ("Content-Type".to_owned(), "application/json".to_owned()),
    ];
    let response = ss_http::request(method, url, &headers, Some(&body), 45)
        .await
        .map_err(|error| {
            BridgeError::new(
                502,
                "SATUSEHAT_CONNECTION",
                format!("Koneksi ke API SatuSehat gagal: {error}"),
            )
        })?;
    let decoded: Value = serde_json::from_str(&response.body).unwrap_or(Value::Null);
    if !(200..300).contains(&response.status) {
        return Err(fhir_error(response.status, &decoded, &response.body));
    }
    Ok(decoded)
}

fn fhir_error(status: u16, value: &Value, body: &str) -> BridgeError {
    let mut messages = Vec::new();
    if let Some(issues) = value.get("issue").and_then(Value::as_array) {
        for issue in issues {
            if let Some(text) = issue
                .get("details")
                .and_then(|details| details.get("text"))
                .and_then(Value::as_str)
            {
                messages.push(text.to_owned());
            } else if let Some(text) = issue.get("diagnostics").and_then(Value::as_str) {
                messages.push(text.to_owned());
            }
        }
    }
    let detail = if !messages.is_empty() {
        messages.join("; ")
    } else if !body.trim().is_empty() {
        body.chars().take(500).collect()
    } else {
        "Kesalahan tidak diketahui".to_owned()
    };
    BridgeError::new(
        if (400..500).contains(&status) { 400 } else { 502 },
        "SATUSEHAT_ERROR",
        format!("SATUSEHAT HTTP {status}: {detail}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reg(unit: &str, kamar: &str) -> SimrsRegistrationRow {
        SimrsRegistrationRow {
            unit: unit.to_owned(),
            kamar: kamar.to_owned(),
            ..Default::default()
        }
    }

    #[test]
    fn maps_registration_unit_to_class_and_location() {
        let plan = plan_for_source(
            "",
            "",
            &[
                reg("LABORATORIUM", ""),
                reg("RANAP 5", "STANDAR-405-1-RANAP 5 (KELAS 3)"),
                reg("INSTALASI GAWAT DARURAT", ""),
            ],
        );
        assert_eq!(plan.class_code, "IMP");
        assert_eq!(plan.location_id, LOCATION_RAWAT_INAP);

        let igd = plan_for_source("IGD", "", &[reg("INSTALASI GAWAT DARURAT", "")]);
        assert_eq!(igd.class_code, "EMER");
        assert_eq!(igd.location_id, LOCATION_IGD);

        let amb = plan_for_source("POLIKLINIK", "", &[reg("POLIKLINIK ANAK", "")]);
        assert_eq!(amb.class_code, "AMB");
        assert_eq!(amb.location_id, LOCATION_RAWAT_JALAN);
    }

    #[test]
    fn menormalkan_kode_icd10_dan_memisahkan_kode_gabungan() {
        assert_eq!(normalize_code("P034"), "P03.4");
        assert_eq!(normalize_code("O631"), "O63.1");
        assert_eq!(normalize_code("s8221"), "S82.21");
        assert_eq!(normalize_code("A09.9"), "A09.9");
        assert_eq!(
            split_concatenated_codes("S3700S399R508"),
            vec!["S37.00", "S39.9", "R50.8"]
        );
        assert_eq!(
            split_concatenated_codes("Z380#########"),
            vec!["Z38.0"]
        );
    }

    #[test]
    fn converts_simrs_date_to_iso() {
        assert_eq!(
            iso_datetime("27/11/2026", false).as_deref(),
            Some("2026-11-27T00:00:00+07:00")
        );
        assert_eq!(
            iso_datetime("2026-12-01", true).as_deref(),
            Some("2026-12-01T23:59:59+07:00")
        );
        assert!(iso_datetime("", false).is_none());
    }
}
