use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::pacs::audit;
use crate::pacs::lock::FileLock;
use crate::pacs::paths;
use crate::pacs::ss_http;

/// Base FHIR R4 SATUSEHAT. Disamakan dengan `satusehat.rs` agar token OAuth2 yang sama dipakai.
pub(crate) const SATUSEHAT_FHIR_BASE: &str = "https://api-satusehat.kemkes.go.id/fhir-r4/v1";
const NIK_SYSTEM: &str = "https://fhir.kemkes.go.id/id/nik";
const NIK_IBU_SYSTEM: &str = "https://fhir.kemkes.go.id/id/nik-ibu";
const PATIENT_PROFILE: &str = "https://fhir.kemkes.go.id/r4/StructureDefinition/Patient";
const ADMIN_CODE_URL: &str =
    "https://fhir.kemkes.go.id/r4/StructureDefinition/administrativeCode";
const BIRTH_PLACE_URL: &str =
    "https://fhir.kemkes.go.id/r4/StructureDefinition/birthPlace";
const CONTACT_SYSTEM: &str = "http://terminology.hl7.org/CodeSystem/v2-0131";

#[derive(Debug, Deserialize)]
pub struct FhirBundle {
    #[serde(default)]
    pub total: Option<u32>,
    #[serde(default)]
    pub entry: Option<Vec<BundleEntry>>,
}

#[derive(Debug, Deserialize)]
pub struct BundleEntry {
    pub resource: PatientResource,
}

#[derive(Debug, Deserialize)]
pub struct PatientResource {
    #[serde(default)]
    pub id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CreatedPatientResponse {
    #[serde(default)]
    pub id: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, Clone, Default)]
pub struct OperationOutcome {
    #[serde(default, rename = "resourceType")]
    pub resource_type: Option<String>,
    #[serde(default)]
    pub issue: Option<Vec<OperationOutcomeIssue>>,
}

#[derive(Debug, Deserialize, Serialize, Clone, Default)]
pub struct OperationOutcomeIssue {
    #[serde(default)]
    pub severity: Option<String>,
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub diagnostics: Option<String>,
    #[serde(default)]
    pub details: Option<OperationOutcomeDetails>,
}

#[derive(Debug, Deserialize, Serialize, Clone, Default)]
pub struct OperationOutcomeDetails {
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub coding: Option<Vec<Coding>>,
}

#[derive(Debug, Serialize, Deserialize, Clone, Default)]
pub struct Coding {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CodeableConcept {
    pub coding: Vec<Coding>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct PatientMeta {
    pub profile: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct PatientIdentifier {
    #[serde(rename = "use", skip_serializing_if = "Option::is_none")]
    pub use_: Option<String>,
    pub system: String,
    pub value: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PatientName {
    #[serde(rename = "use", skip_serializing_if = "Option::is_none")]
    pub use_: Option<String>,
    pub text: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AddressCodePart {
    pub url: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub value_code: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AdministrativeCodeExtension {
    pub url: String,
    pub extension: Vec<AddressCodePart>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PatientAddress {
    #[serde(rename = "use", skip_serializing_if = "Option::is_none")]
    pub use_: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub line: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub city: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub postal_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extension: Vec<AdministrativeCodeExtension>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PatientTelecom {
    pub system: String,
    pub value: String,
    #[serde(rename = "use", skip_serializing_if = "Option::is_none")]
    pub use_: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PatientContact {
    pub relationship: Vec<CodeableConcept>,
    pub name: PatientName,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub telecom: Option<Vec<PatientTelecom>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gender: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub birth_date: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct BirthPlaceExtension {
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value_address: Option<BirthPlaceAddress>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct BirthPlaceAddress {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub city: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CreatePatientPayload {
    pub resource_type: String,
    pub meta: PatientMeta,
    pub identifier: Vec<PatientIdentifier>,
    pub active: bool,
    pub name: Vec<PatientName>,
    pub gender: String,
    pub birth_date: String,
    pub deceased_boolean: bool,
    pub multiple_birth_integer: i32,
    pub address: Vec<PatientAddress>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contact: Option<Vec<PatientContact>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub telecom: Option<Vec<PatientTelecom>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extension: Option<Vec<BirthPlaceExtension>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub marital_status: Option<CodeableConcept>,
}

#[derive(Debug, Clone, Default)]
pub struct PatientResolveInput {
    pub no_rkm_medis: String,
    pub nama: String,
    pub nik: String,
    pub tgl_lahir: String,
    pub jenis_kelamin: String,
    pub is_newborn: bool,
    pub nik_ibu: String,
    pub nama_ibu: String,
    pub tgl_lahir_ibu: String,
    pub jenis_kelamin_ibu: String,
    pub telepon: String,
    pub telepon_ibu: String,
    pub alamat: String,
    pub kota: String,
    pub kodepos: String,
    pub tempat_lahir: String,
    pub provinsi: String,
    pub kabupaten: String,
    pub kecamatan: String,
    pub kelurahan: String,
    pub rt: String,
    pub rw: String,
    pub multiple_birth_integer: Option<i32>,
}

impl PatientResolveInput {
    /// Bayi baru lahir: flag eksplisit atau usia < 1 tahun dengan NIK kosong/sama dengan NIK ibu.
    pub fn is_newborn_like(&self) -> bool {
        if self.is_newborn {
            return true;
        }
        let nik = canonical_nik(&self.nik);
        let nik_ibu = canonical_nik(&self.nik_ibu);
        let nik_kosong_atau_ibu =
            nik.is_empty() || nik == "0000000000000000" || (!nik_ibu.is_empty() && nik == nik_ibu);
        under_one_year(&normalize_date(&self.tgl_lahir)) && nik_kosong_atau_ibu
    }
}

#[derive(Debug, Error, Clone)]
pub enum PatientLookupError {
    #[error("NIK tidak valid (harus 16 digit numerik dan bukan angka dummy)")]
    InvalidNikFormat,
    #[error("Data demografi pasien belum lengkap untuk pendaftaran Patient baru (nama, tanggal lahir, gender, atau kode wilayah Kemendagri)")]
    IncompleteDemographicsForCreate,
    #[error("Patient tidak ditemukan di MPI SatuSehat dan pendaftaran otomatis ditolak: {0}")]
    NotFoundInMpiAndCreateRejected(String),
    #[error("Error transport/API SatuSehat: {0}")]
    ApiTransportError(String),
}

impl PatientLookupError {
    pub fn status_code(&self) -> &'static str {
        match self {
            Self::InvalidNikFormat => "INVALID_NIK",
            Self::IncompleteDemographicsForCreate => "INCOMPLETE_DEMOGRAPHICS",
            Self::NotFoundInMpiAndCreateRejected(_) => "NIK_NOT_FOUND_MPI",
            Self::ApiTransportError(_) => "RETRY_ERROR",
        }
    }

    pub fn is_permanent(&self) -> bool {
        !matches!(self, Self::ApiTransportError(_))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PatientIhsCacheEntry {
    #[serde(default)]
    pub ihs_number: String,
    #[serde(default)]
    pub nama: String,
    #[serde(default)]
    pub nik: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct PatientIhsCacheStore {
    #[serde(default)]
    entries: BTreeMap<String, PatientIhsCacheEntry>,
}

pub struct PatientIhsCache {
    path: PathBuf,
}

impl Default for PatientIhsCache {
    fn default() -> Self {
        Self::new()
    }
}

impl PatientIhsCache {
    pub fn new() -> Self {
        Self {
            path: paths::patient_ihs_cache_file(),
        }
    }

    fn load(&self) -> PatientIhsCacheStore {
        let Ok(raw) = std::fs::read_to_string(&self.path) else {
            return PatientIhsCacheStore::default();
        };
        serde_json::from_str::<PatientIhsCacheStore>(&raw).unwrap_or_default()
    }

    pub fn get(&self, no_rkm_medis: &str) -> Option<String> {
        let key = no_rkm_medis.trim();
        if key.is_empty() {
            return None;
        }
        let store = self.load();
        store
            .entries
            .get(key)
            .map(|entry| entry.ihs_number.trim().to_owned())
            .filter(|value| !value.is_empty())
    }

    pub fn nik_of(&self, no_rkm_medis: &str) -> Option<String> {
        let key = no_rkm_medis.trim();
        if key.is_empty() {
            return None;
        }
        let store = self.load();
        store
            .entries
            .get(key)
            .map(|entry| entry.nik.trim().to_owned())
            .filter(|value| !value.is_empty())
    }

    pub fn save(&self, no_rkm_medis: &str, entry: &PatientIhsCacheEntry) -> Result<(), String> {
        let key = no_rkm_medis.trim();
        if key.is_empty() || entry.ihs_number.trim().is_empty() {
            return Ok(());
        }
        paths::ensure_parent(&self.path);
        let lock_path = self.path.with_extension("lock");
        let _lock = FileLock::acquire(&lock_path, std::time::Duration::from_secs(2));
        let mut store = self.load();
        store.entries.insert(
            key.to_owned(),
            PatientIhsCacheEntry {
                ihs_number: entry.ihs_number.trim().to_owned(),
                nama: entry.nama.trim().to_owned(),
                nik: entry.nik.trim().to_owned(),
                source: entry.source.trim().to_owned(),
                updated_at: audit::now_rfc3339(),
            },
        );
        let body = serde_json::to_string_pretty(&store)
            .map_err(|error| format!("Gagal encode cache Patient IHS: {error}"))?;
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, format!("{body}\n"))
            .map_err(|_| "Tidak bisa menulis cache Patient IHS (cek izin folder data/)".to_owned())?;
        if std::fs::rename(&tmp, &self.path).is_err() {
            let _ = std::fs::remove_file(&self.path);
            std::fs::rename(&tmp, &self.path)
                .map_err(|_| "Tidak bisa menyimpan cache Patient IHS".to_owned())?;
        }
        Ok(())
    }
}

/// Simpan IHS Patient ke cache lokal `data/patient-ihs-cache.json` (pengganti tabel SQL).
pub fn save_patient_ihs_cache(
    no_rkm_medis: &str,
    ihs_number: &str,
    nama: &str,
    nik: &str,
    source: &str,
) -> Result<(), String> {
    let cache = PatientIhsCache::new();
    let entry = PatientIhsCacheEntry {
        ihs_number: ihs_number.to_owned(),
        nama: nama.to_owned(),
        nik: nik.to_owned(),
        source: source.to_owned(),
        updated_at: String::new(),
    };
    cache.save(no_rkm_medis, &entry)
}

pub fn cached_patient_ihs(no_rkm_medis: &str) -> Option<String> {
    PatientIhsCache::new().get(no_rkm_medis)
}

/// Resolusi IHS Patient SATUSEHAT dengan cache lokal + fallback pendaftaran otomatis.
pub async fn resolve_patient_ihs(
    token: &str,
    input: &PatientResolveInput,
) -> Result<String, PatientLookupError> {
    if let Some(id) = cached_patient_ihs(&input.no_rkm_medis) {
        return Ok(id);
    }

    let birthdate = normalize_date(&input.tgl_lahir);
    if input.is_newborn_like() {
        resolve_newborn_patient(token, input, &birthdate).await
    } else {
        resolve_adult_patient(token, input, &birthdate).await
    }
}

async fn resolve_newborn_patient(
    token: &str,
    input: &PatientResolveInput,
    birthdate: &str,
) -> Result<String, PatientLookupError> {
    let nik_ibu = canonical_nik(&input.nik_ibu);
    if !valid_nik(&nik_ibu) {
        return Err(PatientLookupError::InvalidNikFormat);
    }

    let mut query = format!(
        "{SATUSEHAT_FHIR_BASE}/Patient?identifier={}",
        crate::pacs::orthanc::encode(&format!("{NIK_IBU_SYSTEM}|{nik_ibu}"))
    );
    if !birthdate.is_empty() {
        query.push_str("&birthdate=");
        query.push_str(&crate::pacs::orthanc::encode(birthdate));
    }
    if let Some(id) = find_patient_id(token, &query).await? {
        save_patient_ihs_cache(
            &input.no_rkm_medis,
            &id,
            &input.nama,
            &nik_ibu,
            "GET_NIK_IBU",
        )
        .ok();
        return Ok(id);
    }

    validate_demographics(input, birthdate, true)?;

    let payload = create_patient_payload(input, birthdate, true);
    let id = create_patient(token, &payload, input, &nik_ibu, "POST_NIK_IBU").await?;
    Ok(id)
}

async fn resolve_adult_patient(
    token: &str,
    input: &PatientResolveInput,
    birthdate: &str,
) -> Result<String, PatientLookupError> {
    let nik = canonical_nik(&input.nik);
    if !valid_nik(&nik) {
        return Err(PatientLookupError::InvalidNikFormat);
    }

    let query = format!(
        "{SATUSEHAT_FHIR_BASE}/Patient?identifier={}",
        crate::pacs::orthanc::encode(&format!("{NIK_SYSTEM}|{nik}"))
    );
    if let Some(id) = find_patient_id(token, &query).await? {
        save_patient_ihs_cache(&input.no_rkm_medis, &id, &input.nama, &nik, "GET_NIK").ok();
        return Ok(id);
    }

    validate_demographics(input, birthdate, false)?;

    let payload = create_patient_payload(input, birthdate, false);
    let id = create_patient(token, &payload, input, &nik, "POST_NIK").await?;
    Ok(id)
}

async fn find_patient_id(
    token: &str,
    url: &str,
) -> Result<Option<String>, PatientLookupError> {
    let headers = vec![
        ("Authorization".to_owned(), format!("Bearer {token}")),
        ("Accept".to_owned(), "application/json".to_owned()),
    ];
    let response = ss_http::request("GET", url, &headers, None, 30)
        .await
        .map_err(|error| {
            PatientLookupError::ApiTransportError(format!("Koneksi ke API SatuSehat gagal: {error}"))
        })?;

    if response.status == 429 || response.status >= 500 {
        return Err(PatientLookupError::ApiTransportError(format!(
            "GET /Patient HTTP {}",
            response.status
        )));
    }
    if !(200..300).contains(&response.status) {
        return Err(PatientLookupError::ApiTransportError(format!(
            "GET /Patient HTTP {}: {}",
            response.status,
            truncate_body(&response.body)
        )));
    }
    let Ok(bundle) = serde_json::from_str::<FhirBundle>(&response.body) else {
        return Err(PatientLookupError::ApiTransportError(
            "Respons GET /Patient bukan Bundle FHIR yang valid".to_owned(),
        ));
    };
    let Some(entries) = bundle.entry else {
        return Ok(None);
    };
    Ok(entries
        .into_iter()
        .filter_map(|entry| entry.resource.id)
        .map(|id| id.trim().to_owned())
        .find(|id| !id.is_empty()))
}

async fn create_patient(
    token: &str,
    payload: &CreatePatientPayload,
    input: &PatientResolveInput,
    nik_for_cache: &str,
    source: &str,
) -> Result<String, PatientLookupError> {
    let url = format!("{SATUSEHAT_FHIR_BASE}/Patient");
    let body = serde_json::to_string(payload).map_err(|error| {
        PatientLookupError::ApiTransportError(format!("Gagal encode payload Patient: {error}"))
    })?;
    let headers = vec![
        ("Authorization".to_owned(), format!("Bearer {token}")),
        ("Accept".to_owned(), "application/json".to_owned()),
        ("Content-Type".to_owned(), "application/json".to_owned()),
    ];
    let response = ss_http::request("POST", &url, &headers, Some(&body), 30)
        .await
        .map_err(|error| {
            PatientLookupError::ApiTransportError(format!("Koneksi ke API SatuSehat gagal: {error}"))
        })?;

    if response.status == 429 || response.status >= 500 {
        return Err(PatientLookupError::ApiTransportError(format!(
            "POST /Patient HTTP {}: {}",
            response.status,
            truncate_body(&response.body)
        )));
    }
    if response.status == 400 || response.status == 422 || (400..500).contains(&response.status) {
        let message = operation_outcome_message(&response.body);
        return Err(PatientLookupError::NotFoundInMpiAndCreateRejected(message));
    }
    if !(200..300).contains(&response.status) {
        return Err(PatientLookupError::ApiTransportError(format!(
            "POST /Patient HTTP {}: {}",
            response.status,
            truncate_body(&response.body)
        )));
    }

    let created = serde_json::from_str::<CreatedPatientResponse>(&response.body).map_err(|_| {
        PatientLookupError::ApiTransportError(format!(
            "Respons POST /Patient bukan Patient yang valid: {}",
            truncate_body(&response.body)
        ))
    })?;
    let id = created
        .id
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            PatientLookupError::ApiTransportError(
                "SATUSEHAT tidak mengembalikan IHS Patient pada respons pendaftaran".to_owned(),
            )
        })?;
    save_patient_ihs_cache(&input.no_rkm_medis, &id, &input.nama, nik_for_cache, source).ok();
    Ok(id)
}

fn validate_demographics(
    input: &PatientResolveInput,
    birthdate: &str,
    newborn: bool,
) -> Result<(), PatientLookupError> {
    let nama = if newborn {
        if input.nama.trim().is_empty() {
            format!("By. Ny. {}", input.nama_ibu.trim())
        } else {
            input.nama.trim().to_owned()
        }
    } else {
        input.nama.trim().to_owned()
    };
    let nama_lengkap = !nama.is_empty() && nama != "By. Ny.";
    let gender_valid = normalize_gender(&input.jenis_kelamin) != "unknown";
    let region_lengkap = [&input.provinsi, &input.kabupaten, &input.kecamatan, &input.kelurahan]
        .iter()
        .all(|code| !code.trim().is_empty() && code.chars().all(|ch| ch.is_ascii_digit()));
    let mother_contact_valid = if newborn {
        !input.nama_ibu.trim().is_empty() && valid_nik(&canonical_nik(&input.nik_ibu))
    } else {
        true
    };
    if !nama_lengkap
        || birthdate.is_empty()
        || !gender_valid
        || !region_lengkap
        || input.alamat.trim().is_empty()
        || !mother_contact_valid
    {
        return Err(PatientLookupError::IncompleteDemographicsForCreate);
    }
    Ok(())
}

pub fn create_patient_payload(
    input: &PatientResolveInput,
    birthdate: &str,
    newborn: bool,
) -> CreatePatientPayload {
    let (identifier_system, identifier_value) = if newborn {
        (NIK_IBU_SYSTEM, canonical_nik(&input.nik_ibu))
    } else {
        (NIK_SYSTEM, canonical_nik(&input.nik))
    };
    let name_text = if newborn && input.nama.trim().is_empty() {
        format!("By. Ny. {}", input.nama_ibu.trim())
    } else {
        input.nama.trim().to_owned()
    };
    let gender = normalize_gender(&input.jenis_kelamin).to_owned();
    let multiple_birth_integer = input
        .multiple_birth_integer
        .filter(|value| *value > 0)
        .unwrap_or(1);

    let mut parts = vec![
        AddressCodePart {
            url: "province".to_owned(),
            value_code: digits_only(&input.provinsi),
        },
        AddressCodePart {
            url: "city".to_owned(),
            value_code: digits_only(&input.kabupaten),
        },
        AddressCodePart {
            url: "district".to_owned(),
            value_code: digits_only(&input.kecamatan),
        },
        AddressCodePart {
            url: "village".to_owned(),
            value_code: digits_only(&input.kelurahan),
        },
    ];
    if !input.rt.trim().is_empty() {
        parts.push(AddressCodePart {
            url: "rt".to_owned(),
            value_code: digits_only(&input.rt),
        });
    }
    if !input.rw.trim().is_empty() {
        parts.push(AddressCodePart {
            url: "rw".to_owned(),
            value_code: digits_only(&input.rw),
        });
    }

    let address = PatientAddress {
        use_: Some("home".to_owned()),
        line: if input.alamat.trim().is_empty() {
            Vec::new()
        } else {
            vec![input.alamat.trim().to_owned()]
        },
        city: if input.kota.trim().is_empty() {
            None
        } else {
            Some(input.kota.trim().to_owned())
        },
        postal_code: if input.kodepos.trim().is_empty() {
            None
        } else {
            Some(input.kodepos.trim().to_owned())
        },
        country: Some("ID".to_owned()),
        extension: vec![AdministrativeCodeExtension {
            url: ADMIN_CODE_URL.to_owned(),
            extension: parts,
        }],
    };

    let telecom = if input.telepon.trim().is_empty() {
        None
    } else {
        Some(vec![PatientTelecom {
            system: "phone".to_owned(),
            value: input.telepon.trim().to_owned(),
            use_: Some("mobile".to_owned()),
        }])
    };

    let contact = if newborn {
        let mut contact_telecom = Vec::new();
        if !input.telepon_ibu.trim().is_empty() {
            contact_telecom.push(PatientTelecom {
                system: "phone".to_owned(),
                value: input.telepon_ibu.trim().to_owned(),
                use_: Some("mobile".to_owned()),
            });
        }
        let mother_name = if input.nama_ibu.trim().is_empty() {
            "Ibu Pasien".to_owned()
        } else {
            input.nama_ibu.trim().to_owned()
        };
        let mother_gender = normalize_gender(&input.jenis_kelamin_ibu);
        let mother_birth_date = normalize_date(&input.tgl_lahir_ibu);
        Some(vec![PatientContact {
            relationship: vec![CodeableConcept {
                coding: vec![Coding {
                    system: Some(CONTACT_SYSTEM.to_owned()),
                    code: Some("N".to_owned()),
                    display: Some("Next-of-Kin".to_owned()),
                }],
            }],
            name: PatientName {
                use_: Some("official".to_owned()),
                text: mother_name,
            },
            telecom: if contact_telecom.is_empty() {
                None
            } else {
                Some(contact_telecom)
            },
            gender: if mother_gender == "unknown" {
                Some("female".to_owned())
            } else {
                Some(mother_gender.to_owned())
            },
            birth_date: if mother_birth_date.is_empty() {
                None
            } else {
                Some(mother_birth_date)
            },
        }])
    } else {
        None
    };

    let extension = if input.tempat_lahir.trim().is_empty() {
        None
    } else {
        Some(vec![BirthPlaceExtension {
            url: BIRTH_PLACE_URL.to_owned(),
            value_address: Some(BirthPlaceAddress {
                city: Some(input.tempat_lahir.trim().to_owned()),
            }),
        }])
    };

    let marital_status = if newborn {
        Some(CodeableConcept {
            coding: vec![Coding {
                system: Some("http://terminology.hl7.org/CodeSystem/v3-MaritalStatus".to_owned()),
                code: Some("S".to_owned()),
                display: Some("Never Married".to_owned()),
            }],
        })
    } else {
        None
    };

    CreatePatientPayload {
        resource_type: "Patient".to_owned(),
        meta: PatientMeta {
            profile: vec![PATIENT_PROFILE.to_owned()],
        },
        identifier: vec![PatientIdentifier {
            use_: Some("official".to_owned()),
            system: identifier_system.to_owned(),
            value: identifier_value,
        }],
        active: true,
        name: vec![PatientName {
            use_: Some("official".to_owned()),
            text: name_text,
        }],
        gender,
        birth_date: birthdate.to_owned(),
        deceased_boolean: false,
        multiple_birth_integer,
        address: vec![address],
        contact,
        telecom,
        extension,
        marital_status,
    }
}

pub fn operation_outcome_message(body: &str) -> String {
    let Ok(outcome) = serde_json::from_str::<OperationOutcome>(body) else {
        return truncate_body(body);
    };
    let mut messages = Vec::new();
    for issue in outcome.issue.unwrap_or_default() {
        if let Some(text) = issue
            .details
            .as_ref()
            .and_then(|details| details.text.as_deref())
            .map(str::trim)
            .filter(|text| !text.is_empty())
        {
            messages.push(text.to_owned());
        }
        if let Some(diagnostics) = issue
            .diagnostics
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
        {
            if !messages.iter().any(|item| item == diagnostics) {
                messages.push(diagnostics.to_owned());
            }
        }
        if let Some(details) = issue.details {
            for coding in details.coding.unwrap_or_default() {
                if let Some(display) = coding
                    .display
                    .as_deref()
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                {
                    if !messages.iter().any(|item| item == display) {
                        messages.push(display.to_owned());
                    }
                }
            }
        }
    }
    if messages.is_empty() {
        truncate_body(body)
    } else {
        messages.join("; ")
    }
}

fn truncate_body(body: &str) -> String {
    let text = body.trim();
    if text.is_empty() {
        return "tanpa pesan".to_owned();
    }
    text.chars().take(500).collect()
}

pub fn canonical_nik(value: &str) -> String {
    digits_only(value)
}

pub fn valid_nik(nik: &str) -> bool {
    let nik = canonical_nik(nik);
    if nik.len() != 16 {
        return false;
    }
    if nik == "0000000000000000" {
        return false;
    }
    // Placeholder SIMRS (999...) juga bukan NIK Dukcapil.
    if nik.chars().all(|ch| ch == '9') || nik.chars().all(|ch| ch == '0') {
        return false;
    }
    true
}

pub fn normalize_gender(value: &str) -> &'static str {
    match value.trim().to_ascii_uppercase().as_str() {
        "L" | "LAKI-LAKI" | "LAKI LAKI" | "PRIA" | "MALE" | "M" => "male",
        "P" | "PEREMPUAN" | "WANITA" | "FEMALE" | "F" => "female",
        _ => "unknown",
    }
}

/// Normalisasi tanggal SIMRS (`dd-mm-yyyy`, `dd/mm/yyyy`, `yyyymmdd`, `yyyy-mm-dd`) ke `YYYY-MM-DD`.
pub fn normalize_date(value: &str) -> String {
    let raw = value.trim();
    if raw.is_empty() {
        return String::new();
    }
    let digits = digits_only(raw);
    let (year, month, day) = if raw.contains('-') || raw.contains('/') {
        let parts = raw
            .split(['-', '/', ' ', 'T'])
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>();
        if parts.len() >= 3 {
            let first = digits_only(parts[0]);
            let second = digits_only(parts[1]);
            let third = digits_only(parts[2]);
            if first.len() == 4 {
                (first, second, third)
            } else {
                (third, second, first)
            }
        } else if digits.len() == 8 {
            (digits[0..4].to_owned(), digits[4..6].to_owned(), digits[6..8].to_owned())
        } else {
            return String::new();
        }
    } else if digits.len() == 8 {
        // SIMRS umumnya `yyyymmdd`; dukung `ddmmyyyy` bila tahun jelas di belakang.
        if digits[0..4].parse::<u32>().unwrap_or(0) >= 1900 {
            (
                digits[0..4].to_owned(),
                digits[4..6].to_owned(),
                digits[6..8].to_owned(),
            )
        } else {
            (
                digits[4..8].to_owned(),
                digits[2..4].to_owned(),
                digits[0..2].to_owned(),
            )
        }
    } else {
        return String::new();
    };
    if year.len() != 4 || month.is_empty() || day.is_empty() {
        return String::new();
    }
    let month_num = month.parse::<u32>().unwrap_or(0);
    let day_num = day.parse::<u32>().unwrap_or(0);
    if !(1..=12).contains(&month_num) || !(1..=31).contains(&day_num) {
        return String::new();
    }
    format!("{year}-{month:0>2}-{day:0>2}")
}

pub(crate) fn under_one_year(birthdate: &str) -> bool {
    let mut parts = birthdate.split('-');
    let Ok(year) = parts.next().unwrap_or("").parse::<i32>() else {
        return false;
    };
    let Ok(month) = parts.next().unwrap_or("").parse::<u32>() else {
        return false;
    };
    let Ok(day) = parts.next().unwrap_or("").parse::<u32>() else {
        return false;
    };
    let (today_year, today_month, today_day, _, _, _) = audit::local_parts();
    let age_years = today_year - year
        - if (today_month as i32, today_day as i32) < (month as i32, day as i32) {
            1
        } else {
            0
        };
    (0..1).contains(&age_years)
}

fn digits_only(value: &str) -> String {
    value.chars().filter(|ch| ch.is_ascii_digit()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payload_dewasa_memakai_camel_case_dan_kode_wilayah() {
        let input = PatientResolveInput {
            no_rkm_medis: "RM001".to_owned(),
            nama: "BUDI SANTOSO".to_owned(),
            nik: "3212056408840001".to_owned(),
            tgl_lahir: "1984-08-24".to_owned(),
            jenis_kelamin: "L".to_owned(),
            alamat: "JL MERDEKA".to_owned(),
            kota: "INDRAMAYU".to_owned(),
            kodepos: "45201".to_owned(),
            tempat_lahir: "INDRAMAYU".to_owned(),
            provinsi: "32".to_owned(),
            kabupaten: "3212".to_owned(),
            kecamatan: "321201".to_owned(),
            kelurahan: "3212012011".to_owned(),
            ..Default::default()
        };
        let payload = create_patient_payload(&input, "1984-08-24", false);
        let value = serde_json::to_value(&payload).unwrap();
        assert_eq!(value["resourceType"], "Patient");
        assert_eq!(value["birthDate"], "1984-08-24");
        assert_eq!(value["deceasedBoolean"], false);
        assert_eq!(value["multipleBirthInteger"], 1);
        assert_eq!(value["identifier"][0]["system"], NIK_SYSTEM);
        assert_eq!(
            value["address"][0]["extension"][0]["extension"][0]["valueCode"],
            "32"
        );
        assert!(value.get("contact").is_none());
    }

    #[test]
    fn payload_bayi_memakai_nik_ibu_dan_contact_next_of_kin() {
        let input = PatientResolveInput {
            no_rkm_medis: "RM002".to_owned(),
            nama: "KARLINATUN MUAMALAH".to_owned(),
            is_newborn: true,
            nik_ibu: "3212234807940004".to_owned(),
            nama_ibu: "DAYI".to_owned(),
            jenis_kelamin: "P".to_owned(),
            alamat: "HAURGEULIS".to_owned(),
            kota: "INDRAMAYU".to_owned(),
            tempat_lahir: "INDRAMAYU".to_owned(),
            provinsi: "32".to_owned(),
            kabupaten: "3212".to_owned(),
            kecamatan: "321201".to_owned(),
            kelurahan: "3212012011".to_owned(),
            ..Default::default()
        };
        let payload = create_patient_payload(&input, "2026-11-23", true);
        let value = serde_json::to_value(&payload).unwrap();
        assert_eq!(value["identifier"][0]["system"], NIK_IBU_SYSTEM);
        assert_eq!(value["identifier"][0]["value"], "3212234807940004");
        assert_eq!(value["multipleBirthInteger"], 1);
        assert_eq!(value["contact"][0]["relationship"][0]["coding"][0]["code"], "N");
        assert_eq!(value["contact"][0]["name"]["text"], "DAYI");
        assert_eq!(value["maritalStatus"]["coding"][0]["code"], "S");
    }

    #[test]
    fn validasi_nik_menolak_dummy_dan_format_salah() {
        assert!(!valid_nik("0000000000000000"));
        assert!(!valid_nik("9999999999999999"));
        assert!(!valid_nik("12345"));
        assert!(!valid_nik("321205640884000A"));
        assert!(valid_nik("3212056408840001"));
    }

    #[test]
    fn normalisasi_tanggal_dan_gender() {
        assert_eq!(normalize_date("23-11-2026"), "2026-11-23");
        assert_eq!(normalize_date("20261123"), "2026-11-23");
        assert_eq!(normalize_gender("P"), "female");
        assert_eq!(normalize_gender("L"), "male");
        assert_eq!(normalize_gender("X"), "unknown");
    }

    #[test]
    fn operation_outcome_dibaca_ke_pesan() {
        let body = r#"{"resourceType":"OperationOutcome","issue":[{"severity":"error","code":"invalid","details":{"text":"nama_lengkap TIDAK SESUAI"},"diagnostics":"Dukcapil reject"}]}"#;
        let message = operation_outcome_message(body);
        assert!(message.contains("nama_lengkap TIDAK SESUAI"));
        assert!(message.contains("Dukcapil reject"));
    }

    #[test]
    fn status_error_pemetaan_antrean() {
        assert_eq!(PatientLookupError::InvalidNikFormat.status_code(), "INVALID_NIK");
        assert_eq!(
            PatientLookupError::IncompleteDemographicsForCreate.status_code(),
            "INCOMPLETE_DEMOGRAPHICS"
        );
        assert_eq!(
            PatientLookupError::NotFoundInMpiAndCreateRejected("x".to_owned()).status_code(),
            "NIK_NOT_FOUND_MPI"
        );
        assert_eq!(
            PatientLookupError::ApiTransportError("x".to_owned()).status_code(),
            "RETRY_ERROR"
        );
        assert!(!PatientLookupError::ApiTransportError("x".to_owned()).is_permanent());
        assert!(PatientLookupError::InvalidNikFormat.is_permanent());
    }
}
