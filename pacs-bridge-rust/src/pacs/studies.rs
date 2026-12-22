use std::collections::HashMap;

use serde_json::{Map, Value};

use crate::pacs::error::BridgeError;
use crate::pacs::orthanc::{BinaryStream, OrthancClient, encode, with_query};
use crate::pacs::watermark::{self, WatermarkInfo};
use crate::pacs::zip::ZipWriter;

pub const MIME_PNG: &str = "image/png";
pub const MIME_JPEG: &str = "image/jpeg";
pub const MIME_DICOM: &str = "application/dicom";
pub const MIME_PDF: &str = "application/pdf";

const MODALITY_DATE_MAX: usize = 8;
/// Modalitas yang gambarnya TIDAK diberi watermark: citra USG/ECG sudah memuat identitas
/// pasien dari alat.
const NO_WATERMARK_MODALITIES: [&str; 2] = ["US", "ECG"];
/// Modalitas yang study-nya bercampur B-mode dan Color/Power Doppler.
const COLOR_PREFERRED_MODALITIES: [&str; 1] = ["US"];

#[derive(Debug, Clone)]
pub struct InstanceRef {
    pub study_uid: String,
    pub series_uid: String,
    pub instance_uid: String,
    pub instance_id: String,
    pub modality: String,
}

#[derive(Debug, Clone)]
pub struct RenderedImage {
    pub content: Vec<u8>,
    pub mime: String,
    pub filename: String,
    pub study_id: String,
}

#[derive(Debug, Clone)]
pub struct RenderedFile {
    pub name: String,
    pub content: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct JpegArchive {
    pub content: Vec<u8>,
    pub filename: String,
    pub folder: String,
}

/// Service baca study & gambar dari Orthanc.
#[derive(Debug, Clone)]
pub struct StudyService {
    client: OrthancClient,
    modality_date_memo: HashMap<String, HashMap<String, StudyMeta>>,
}

/// Modalitas + StationName per study (dari seri), di-cache per tanggal.
#[derive(Debug, Clone, Default)]
struct StudyMeta {
    modality: String,
    station: String,
}

impl StudyService {
    pub fn new(client: OrthancClient) -> Self {
        Self {
            client,
            modality_date_memo: HashMap::new(),
        }
    }

    pub fn client(&self) -> &OrthancClient {
        &self.client
    }

    pub async fn find_by_accession(
        &self,
        accession_number: &str,
    ) -> Result<Vec<Value>, BridgeError> {
        self.find_expanded(query_one("AccessionNumber", accession_number), 0)
            .await
    }

    pub async fn find_by_patient_id(
        &self,
        patient_id: &str,
        limit: usize,
    ) -> Result<Vec<Value>, BridgeError> {
        self.find_ordered(query_one("PatientID", patient_id), limit)
            .await
    }

    /// Cari study berdasarkan nama pasien (parsial, wildcard `*`).
    pub async fn find_by_patient_name(
        &self,
        name: &str,
        limit: usize,
    ) -> Result<Vec<Value>, BridgeError> {
        let words: Vec<String> = name
            .to_uppercase()
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|word| !word.is_empty())
            .take(8)
            .map(str::to_owned)
            .collect();
        if words.is_empty() {
            return Ok(Vec::new());
        }
        let pattern = format!("*{}*", words.join("*"));

        self.find_ordered(query_one("PatientName", &pattern), limit)
            .await
    }

    /// Cari satu study dari kunci apa pun: AccessionNumber, ID Orthanc, DICOM UID, atau No. RM.
    pub async fn find_one_by_key(&mut self, key: &str) -> Result<Option<Value>, BridgeError> {
        let key = key.trim();
        if key.is_empty() {
            return Ok(None);
        }

        if is_dicom_uid(key) {
            return self.find_one_by_uid(key).await;
        }

        if is_orthanc_id(key) {
            return self.study_or_null(key).await;
        }

        let studies = self.find_by_accession(key).await?;
        if let Some(first) = studies.into_iter().next() {
            return Ok(Some(first));
        }

        Ok(self.find_by_patient_id(key, 1).await?.into_iter().next())
    }

    async fn find_one_by_uid(&self, uid: &str) -> Result<Option<Value>, BridgeError> {
        for hit in self.client.lookup(uid).await.map_err(BridgeError::from)? {
            let Some(object) = hit.as_object() else {
                continue;
            };
            let id = object
                .get("ID")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            if id.is_empty() {
                continue;
            }

            let kind = object
                .get("Type")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_lowercase();
            let study_id = match kind.as_str() {
                "study" => id.clone(),
                "series" => {
                    let series = self.client.series(&id).await.map_err(BridgeError::from)?;
                    text_of(series.get("ParentStudy"))
                }
                "instance" => {
                    let instance = self.client.instance(&id).await.map_err(BridgeError::from)?;
                    let series_id = text_of(instance.get("ParentSeries"));
                    if series_id.is_empty() {
                        String::new()
                    } else {
                        let series = self
                            .client
                            .series(&series_id)
                            .await
                            .map_err(BridgeError::from)?;
                        text_of(series.get("ParentStudy"))
                    }
                }
                _ => String::new(),
            };

            if !study_id.is_empty()
                && let Some(study) = self.study_or_null(&study_id).await?
            {
                return Ok(Some(study));
            }
        }

        Ok(None)
    }

    async fn study_or_null(&self, study_id: &str) -> Result<Option<Value>, BridgeError> {
        match self.client.study(study_id).await {
            Ok(study) => {
                if study.is_null() {
                    Ok(None)
                } else {
                    Ok(Some(study))
                }
            }
            Err(error) if error.status == 404 => Ok(None),
            Err(error) => Err(BridgeError::from(error)),
        }
    }

    /// Lengkapi `MainDicomTags.Modality` tiap study dengan modalitas seri-seri nya
    /// (Orthanc tidak menyimpan Modality di level Study).
    pub async fn attach_modalities(
        &mut self,
        mut studies: Vec<Value>,
        date: Option<&str>,
    ) -> Result<Vec<Value>, BridgeError> {
        if studies.is_empty() {
            return Ok(studies);
        }

        let mut map: HashMap<String, StudyMeta> = HashMap::new();
        for day in modality_dates(&studies, date) {
            let day_map = self.study_meta_by_date(&day).await;
            map.extend(day_map);
        }

        for study in &mut studies {
            let id = text_of(study.get("ID"));
            if id.is_empty() {
                continue;
            }
            let Some(meta) = map.get(&id) else {
                continue;
            };

            let Some(object) = study.as_object_mut() else {
                continue;
            };
            let tags = object
                .entry("MainDicomTags")
                .or_insert_with(|| Value::Object(Map::new()));
            if let Some(tags) = tags.as_object_mut() {
                if !meta.modality.is_empty() {
                    tags.insert(
                        "Modality".to_owned(),
                        Value::String(meta.modality.clone()),
                    );
                }
                // StationName dipakai viewer/dashboard untuk membedakan alat
                // bermodalitas sama (mis. USG vs USG Jantung).
                if !meta.station.is_empty() {
                    tags.insert(
                        "StationName".to_owned(),
                        Value::String(meta.station.clone()),
                    );
                }
            }
        }

        Ok(studies)
    }

    async fn study_meta_by_date(&mut self, date: &str) -> HashMap<String, StudyMeta> {
        if let Some(cached) = self.modality_date_memo.get(date) {
            return cached.clone();
        }

        let series = self
            .client
            .find(&query_one("StudyDate", date), "Series", 0, true, &[])
            .await;

        let mut map: HashMap<String, StudyMeta> = HashMap::new();
        if let Ok(series) = series {
            for item in series {
                let study_id = text_of(item.get("ParentStudy"));
                let tags = item.get("MainDicomTags");
                let modality = text_of(tags.and_then(|tags| tags.get("Modality"))).to_uppercase();
                let station = text_of(tags.and_then(|tags| tags.get("StationName")));
                if study_id.is_empty() || modality.is_empty() {
                    continue;
                }

                let entry = map.entry(study_id).or_default();
                if !entry.modality.split('/').any(|value| value == modality) {
                    if entry.modality.is_empty() {
                        entry.modality = modality;
                    } else {
                        entry.modality.push('/');
                        entry.modality.push_str(&modality);
                    }
                }
                if entry.station.is_empty() && !station.is_empty() {
                    entry.station = station;
                }
            }
        }

        self.modality_date_memo
            .insert(date.to_owned(), map.clone());

        map
    }

    /// Study dengan StudyDate setelah tanggal tertentu (jam alat bisa maju sehari).
    pub async fn newer_than(&self, date: &str, limit: usize) -> Result<Vec<Value>, BridgeError> {
        let next = add_one_day(date);

        self.find_ordered(query_one("StudyDate", &format!("{next}-")), limit)
            .await
    }

    /// Study terbaru (urut tanggal + jam study menurun).
    pub async fn recent(
        &self,
        limit: usize,
        date: Option<&str>,
    ) -> Result<Vec<Value>, BridgeError> {
        let query = match date.filter(|value| !value.is_empty()) {
            Some(date) => query_one("StudyDate", date),
            None => Map::new(),
        };

        self.find_ordered(query, limit).await
    }

    /// Saring study berdasarkan kode modalitas; study dengan modalitas gabungan (`DX/US`)
    /// ikut cocok bila salah satu sama.
    pub fn filter_by_modality(studies: Vec<Value>, modality: &str) -> Vec<Value> {
        let modality = modality.trim().to_uppercase();
        if modality.is_empty() {
            return studies;
        }

        studies
            .into_iter()
            .filter(|study| {
                let value = study
                    .get("MainDicomTags")
                    .and_then(|tags| tags.get("Modality"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_uppercase();

                value.split('/').any(|part| part == modality)
            })
            .collect()
    }

    async fn find_ordered(
        &self,
        query: Map<String, Value>,
        limit: usize,
    ) -> Result<Vec<Value>, BridgeError> {
        let order = [
            ("DicomTag", "StudyDate", "DESC"),
            ("DicomTag", "StudyTime", "DESC"),
        ];

        match self.client.find(&query, "Study", limit, true, &order).await {
            Ok(studies) => Ok(studies),
            // Orthanc lama / backend tanpa ExtendedFind: ambil semua lalu urutkan lokal.
            Err(_) => {
                let studies = self.find_expanded(query, 0).await?;
                let mut studies = sort_by_study_time_desc(studies);
                if limit > 0 && studies.len() > limit {
                    studies.truncate(limit);
                }

                Ok(studies)
            }
        }
    }

    async fn find_expanded(
        &self,
        query: Map<String, Value>,
        limit: usize,
    ) -> Result<Vec<Value>, BridgeError> {
        self.client
            .find(&query, "Study", limit, true, &[])
            .await
            .map_err(BridgeError::from)
    }

    /// Saring study menurut alat pengirim: `StationName` study (bila diisi) atau
    /// metadata Orthanc `RemoteAET` (AET pengirim C-STORE).
    pub async fn filter_by_station(
        &self,
        studies: Vec<Value>,
        aet: Option<&str>,
        station: Option<&str>,
    ) -> Vec<Value> {
        let wanted_aet = aet.unwrap_or("").trim();
        let wanted_station = station.unwrap_or("").trim();
        if wanted_aet.is_empty() && wanted_station.is_empty() {
            return studies;
        }

        // StationName sudah diisi attach_modalities → cek murah dulu.
        let mut out: Vec<Value> = Vec::new();
        let mut pending: Vec<Value> = Vec::new();
        for study in studies {
            if !wanted_station.is_empty() && station_matches(&study, wanted_station) {
                out.push(study);
            } else if wanted_aet.is_empty() {
                continue;
            } else {
                pending.push(study);
            }
        }
        if wanted_aet.is_empty() {
            return out;
        }

        let this = self;
        for chunk in pending.chunks(16) {
            let checks = chunk.iter().map(|study| async move {
                let matched = this
                    .source_aet(study)
                    .await
                    .map(|value| value.eq_ignore_ascii_case(wanted_aet))
                    .unwrap_or(false);
                (study, matched)
            });
            for (study, matched) in futures_util::future::join_all(checks).await {
                if matched {
                    out.push(study.clone());
                }
            }
        }

        out
    }

    /// AET pengirim (metadata `RemoteAET`) seri pertama satu study.
    pub async fn source_aet(&self, study: &Value) -> Option<String> {
        let series_id = array_of_strings(study.get("Series")).into_iter().next()?;
        self.series_source_aet(&series_id).await
    }

    /// Modality + StationName satu instance (dari seri induknya).
    pub async fn instance_series_info(
        &self,
        instance_id: &str,
    ) -> Result<(String, String), BridgeError> {
        let instance = self
            .client
            .instance(instance_id)
            .await
            .map_err(BridgeError::from)?;
        let series_id = text_of(instance.get("ParentSeries"));
        if series_id.is_empty() {
            return Ok((String::new(), String::new()));
        }
        let series = self
            .client
            .series(&series_id)
            .await
            .map_err(BridgeError::from)?;
        let tags = series.get("MainDicomTags");

        Ok((
            text_of(tags.and_then(|tags| tags.get("Modality"))).to_uppercase(),
            text_of(tags.and_then(|tags| tags.get("StationName"))),
        ))
    }

    /// AET pengirim (metadata `RemoteAET`) satu instance.
    pub async fn instance_source_aet(&self, instance_id: &str) -> Option<String> {
        let path = format!("/instances/{}/metadata/RemoteAET", encode(instance_id));

        self.plain_metadata(&path).await
    }

    async fn series_source_aet(&self, series_id: &str) -> Option<String> {
        let path = format!("/series/{}/metadata/RemoteAET", encode(series_id));

        self.plain_metadata(&path).await
    }

    /// Metadata Orthanc berbentuk teks biasa (bukan JSON), mis. `RemoteAET`.
    async fn plain_metadata(&self, path: &str) -> Option<String> {
        let raw = self.client.binary(path, &[]).await.ok()?;
        let value = String::from_utf8_lossy(&raw).trim().to_owned();

        if value.is_empty() { None } else { Some(value) }
    }

    pub async fn study(&self, study_id: &str) -> Result<Value, BridgeError> {
        self.client.study(study_id).await.map_err(BridgeError::from)
    }

    pub async fn instances(&self, study_id: &str) -> Result<Vec<String>, BridgeError> {
        self.client
            .study_instances(study_id)
            .await
            .map_err(BridgeError::from)
    }

    /// Render PNG (native Orthanc).
    pub async fn render_png(
        &self,
        instance_id: &str,
        width: Option<u32>,
        height: Option<u32>,
        window: Option<(f64, f64)>,
    ) -> Result<Vec<u8>, BridgeError> {
        let path = format!("/instances/{}/rendered", encode(instance_id));
        let mut query: Vec<(&str, String)> = Vec::new();
        if let Some(width) = width {
            query.push(("width", width.to_string()));
        }
        if let Some(height) = height {
            query.push(("height", height.to_string()));
        }
        // Window/level asli dari pixel data (bukan filter CSS) dipakai viewer
        // supaya interaksi mirip RadiAnt tanpa menarik file DICOM ke browser.
        if let Some((center, window_width)) = window.filter(|(_, width)| *width > 0.0) {
            query.push(("window-center", center.to_string()));
            query.push(("window-width", window_width.to_string()));
        }

        self.client
            .binary(&path, &query)
            .await
            .map_err(BridgeError::from)
    }

    /// Render JPEG (DICOMweb). Parameter width diabaikan server.
    pub async fn render_jpeg(
        &self,
        study_uid: &str,
        series_uid: &str,
        instance_uid: &str,
        quality: u32,
    ) -> Result<Vec<u8>, BridgeError> {
        let path = format!(
            "/dicom-web/studies/{}/series/{}/instances/{}/rendered",
            encode(study_uid),
            encode(series_uid),
            encode(instance_uid)
        );
        let query = [("quality", quality.to_string())];

        self.client
            .binary(&path, &query)
            .await
            .map_err(BridgeError::from)
    }

    /// Instance representatif satu study; untuk US dipilih instance berwarna lebih dulu.
    pub async fn first_instance(
        &mut self,
        study_id: &str,
    ) -> Result<Option<InstanceRef>, BridgeError> {
        let study = self
            .client
            .study(study_id)
            .await
            .map_err(BridgeError::from)?;
        let study_uid = text_of(
            study
                .get("MainDicomTags")
                .and_then(|tags| tags.get("StudyInstanceUID")),
        );
        let series_ids: Vec<String> = array_of_strings(study.get("Series"));
        if series_ids.is_empty() || study_uid.is_empty() {
            return Ok(None);
        }

        let series = self
            .client
            .series(&series_ids[0])
            .await
            .map_err(BridgeError::from)?;
        let instance_ids: Vec<String> = array_of_strings(series.get("Instances"));
        if instance_ids.is_empty() {
            return Ok(None);
        }

        let modality = text_of(
            series
                .get("MainDicomTags")
                .and_then(|tags| tags.get("Modality")),
        )
        .to_uppercase();

        if COLOR_PREFERRED_MODALITIES.contains(&modality.as_str())
            && let Some(colored) = self.first_color_instance(&study_uid, &series_ids).await
        {
            return Ok(Some(colored));
        }

        let instance_id = instance_ids[0].clone();
        let instance = self
            .client
            .instance(&instance_id)
            .await
            .map_err(BridgeError::from)?;

        Ok(Some(InstanceRef {
            study_uid,
            series_uid: text_of(
                series
                    .get("MainDicomTags")
                    .and_then(|tags| tags.get("SeriesInstanceUID")),
            ),
            instance_uid: text_of(
                instance
                    .get("MainDicomTags")
                    .and_then(|tags| tags.get("SOPInstanceUID")),
            ),
            instance_id,
            modality,
        }))
    }

    async fn first_color_instance(
        &self,
        study_uid: &str,
        series_ids: &[String],
    ) -> Option<InstanceRef> {
        for series_id in series_ids {
            let series = match self.client.series(series_id).await {
                Ok(series) => series,
                Err(_) => return None,
            };
            let series_uid = text_of(
                series
                    .get("MainDicomTags")
                    .and_then(|tags| tags.get("SeriesInstanceUID")),
            );
            if series_uid.is_empty() {
                continue;
            }

            let items = match self
                .client
                .instance_color_info(study_uid, &series_uid)
                .await
            {
                Ok(items) => items,
                // DICOMweb tidak tersedia: pakai instance pertama (perilaku lama).
                Err(_) => return None,
            };

            for (sop_uid, colored) in items {
                if !colored {
                    continue;
                }
                let Some(instance_id) = self.instance_id_by_uid(&sop_uid).await else {
                    continue;
                };

                return Some(InstanceRef {
                    study_uid: study_uid.to_owned(),
                    series_uid: series_uid.clone(),
                    instance_uid: sop_uid,
                    instance_id,
                    modality: text_of(
                        series
                            .get("MainDicomTags")
                            .and_then(|tags| tags.get("Modality")),
                    )
                    .to_uppercase(),
                });
            }
        }

        None
    }

    async fn instance_id_by_uid(&self, sop_instance_uid: &str) -> Option<String> {
        let hits = self.client.lookup(sop_instance_uid).await.ok()?;

        for hit in hits {
            let object = hit.as_object()?;
            if object.get("Type").and_then(Value::as_str) == Some("Instance") {
                return object.get("ID").and_then(Value::as_str).map(str::to_owned);
            }
        }

        None
    }

    /// Gambar untuk satu kunci (AccessionNumber / ID Orthanc / DICOM UID).
    pub async fn image_by_key(
        &mut self,
        key: &str,
        format: &str,
        quality: u32,
        width: Option<u32>,
        watermark: bool,
    ) -> Result<Option<RenderedImage>, BridgeError> {
        let Some(study) = self.find_one_by_key(key).await? else {
            return Ok(None);
        };
        let file_base = file_base(&study, key);

        self.image_for_study(&study, &file_base, format, quality, width, watermark)
            .await
    }

    async fn image_for_study(
        &mut self,
        study: &Value,
        file_base: &str,
        format: &str,
        quality: u32,
        width: Option<u32>,
        watermark: bool,
    ) -> Result<Option<RenderedImage>, BridgeError> {
        let study_id = text_of(study.get("ID"));
        if study_id.is_empty() {
            return Ok(None);
        }

        let Some(reference) = self.first_instance(&study_id).await? else {
            return Ok(None);
        };

        // USG: citra sudah memuat identitas pasien dari alat → tanpa watermark.
        let watermark = watermark && watermark_allowed(&reference.modality);

        if format.eq_ignore_ascii_case("jpg") {
            match self
                .render_jpeg(
                    &reference.study_uid,
                    &reference.series_uid,
                    &reference.instance_uid,
                    quality,
                )
                .await
            {
                Ok(content) => {
                    let image = RenderedImage {
                        content,
                        mime: MIME_JPEG.to_owned(),
                        filename: format!("{file_base}.jpg"),
                        study_id,
                    };

                    return Ok(Some(if watermark {
                        apply_watermark(image, study, quality).await
                    } else {
                        image
                    }));
                }
                // 404 = SOPInstanceUID ambigu di DICOMweb → pakai render native (PNG)
                Err(BridgeError { status: 404, .. }) => {}
                Err(error) => return Err(error),
            }
        }

        let image = RenderedImage {
            content: self.render_png(&reference.instance_id, width, None, None).await?,
            mime: MIME_PNG.to_owned(),
            filename: format!("{file_base}.png"),
            study_id,
        };

        Ok(Some(if watermark {
            apply_watermark(image, study, quality).await
        } else {
            image
        }))
    }

    /// Modality satu instance (dari seri induknya), huruf besar.
    pub async fn instance_modality(&self, instance_id: &str) -> Result<String, BridgeError> {
        let instance = self
            .client
            .instance(instance_id)
            .await
            .map_err(BridgeError::from)?;
        let series_id = text_of(instance.get("ParentSeries"));
        if series_id.is_empty() {
            return Ok(String::new());
        }
        let series = self
            .client
            .series(&series_id)
            .await
            .map_err(BridgeError::from)?;

        Ok(text_of(
            series
                .get("MainDicomTags")
                .and_then(|tags| tags.get("Modality")),
        )
        .to_uppercase())
    }

    pub async fn dicom_instance(&self, instance_id: &str) -> Result<Vec<u8>, BridgeError> {
        self.client
            .binary(&format!("/instances/{}/file", encode(instance_id)), &[])
            .await
            .map_err(BridgeError::from)
    }

    async fn instance_encapsulated_mime(&self, instance_id: &str) -> Option<String> {
        let path = format!("/instances/{}/tags?simplify", encode(instance_id));
        let tags = self.client.json("GET", &path, None).await.ok()?;

        encapsulated_mime_from_tags(&tags)
    }

    async fn fetch_encapsulated_document(
        &self,
        instance_id: &str,
        mime: &str,
    ) -> Result<Option<RenderedImage>, BridgeError> {
        let path = format!("/instances/{}/content/0042-0011", encode(instance_id));
        let content = match self.client.binary(&path, &[]).await {
            Ok(content) => content,
            Err(error) if error.status == 404 => return Ok(None),
            Err(error) => return Err(BridgeError::from(error)),
        };
        if content.is_empty() {
            return Ok(None);
        }

        let extension = if mime.eq_ignore_ascii_case(MIME_PDF) {
            "pdf"
        } else {
            "bin"
        };

        Ok(Some(RenderedImage {
            content,
            mime: mime.to_owned(),
            filename: format!("{instance_id}.{extension}"),
            study_id: String::new(),
        }))
    }

    /// Dokumen ter-encapsulate di instance DICOM (tag `0042,0011`), mis. laporan EKG PDF.
    /// `None` bila instance tidak memiliki dokumen.
    pub async fn encapsulated_pdf(
        &self,
        instance_id: &str,
    ) -> Result<Option<RenderedImage>, BridgeError> {
        let Some(mime) = self.instance_encapsulated_mime(instance_id).await else {
            return Ok(None);
        };

        self.fetch_encapsulated_document(instance_id, &mime).await
    }

    /// Dokumen ter-encapsulate pertama milik satu study (mis. `/studies/{key}/pdf`).
    pub async fn pdf_for_study(&self, study: &Value) -> Result<Option<RenderedImage>, BridgeError> {
        let study_id = text_of(study.get("ID"));
        if study_id.is_empty() {
            return Ok(None);
        }

        let study = if study
            .get("Series")
            .and_then(Value::as_array)
            .is_some_and(|series| !series.is_empty())
        {
            study.clone()
        } else {
            self.client
                .study(&study_id)
                .await
                .map_err(BridgeError::from)?
        };

        for series_id in array_of_strings(study.get("Series")) {
            let series = self
                .client
                .series(&series_id)
                .await
                .map_err(BridgeError::from)?;
            let Some(instance_id) = array_of_strings(series.get("Instances")).into_iter().next()
            else {
                continue;
            };
            let Some(mime) = self.instance_encapsulated_mime(&instance_id).await else {
                continue;
            };
            if let Some(document) = self
                .fetch_encapsulated_document(&instance_id, &mime)
                .await?
            {
                return Ok(Some(document));
            }
        }

        Ok(None)
    }

    /// Daftar instance (gambar) satu study, urut sesuai seri Orthanc.
    pub async fn image_list(&self, study_id: &str) -> Result<Vec<Value>, BridgeError> {
        let study = self
            .client
            .study(study_id)
            .await
            .map_err(BridgeError::from)?;
        let mut out = Vec::new();

        for series_id in array_of_strings(study.get("Series")) {
            let series = self
                .client
                .series(&series_id)
                .await
                .map_err(BridgeError::from)?;
            let series_no = series
                .get("MainDicomTags")
                .and_then(|tags| tags.get("SeriesNumber"))
                .and_then(scalar_str)
                .unwrap_or_else(|| "1".to_owned());
            let description = series
                .get("MainDicomTags")
                .and_then(|tags| tags.get("SeriesDescription"))
                .map(|value| text_of(Some(value)))
                .unwrap_or_default();
            let instances = self.series_instances(&series).await;
            let viewer = self
                .series_viewer_info(
                    instances.first().map(|(id, _)| id.as_str()),
                    instances.last().map(|(id, _)| id.as_str()),
                    instances.len(),
                )
                .await;

            for (instance_id, instance_no) in instances {
                out.push(serde_json::json!({
                    "instance_id": instance_id,
                    "series_id": series_id,
                    "series_number": series_no,
                    "series_description": description,
                    "instance_number": instance_no,
                    // Metadata viewer: W/L awal sesuai DICOM + ukuran mm.
                    "window_center": viewer.window_center,
                    "window_width": viewer.window_width,
                    "pixel_spacing": viewer.pixel_spacing,
                    // Orientasi pasien + jarak antar-slice untuk label A/P/L/R dan MPR.
                    "image_orientation": viewer.orientation,
                    "slice_spacing": viewer.slice_spacing,
                    // Dokumen ter-encapsulate (mis. laporan EKG PDF) tidak bisa dirender
                    // Orthanc; dashboard menampilkannya lewat endpoint PDF.
                    "encapsulated_mime": viewer.encapsulated_mime.as_deref(),
                }));
            }
        }

        Ok(out)
    }

    /// Instance satu seri + InstanceNumber. Memakai `/tools/find` + `Expand`
    /// (satu request per seri — CT 320 slice turun dari ~13 s menjadi <1 s);
    /// fallback ke satu request per instance bila Orthanc menolak `Expand`.
    async fn series_instances(&self, series: &Value) -> Vec<(String, String)> {
        let ids = array_of_strings(series.get("Instances"));
        let uid = series
            .get("MainDicomTags")
            .and_then(|tags| tags.get("SeriesInstanceUID"))
            .map(|value| text_of(Some(value)))
            .unwrap_or_default();

        if !uid.is_empty() {
            let query = serde_json::json!({
                "Level": "Instance",
                "Query": { "SeriesInstanceUID": uid },
                "Expand": true,
                "Limit": 10000,
            });
            if let Ok(Value::Array(rows)) =
                self.client.json("POST", "/tools/find", Some(query)).await
            {
                let mut out: Vec<(String, String)> = rows
                    .iter()
                    .filter_map(|row| {
                        let id = text_of(row.get("ID"));
                        if id.is_empty() {
                            return None;
                        }
                        let number = row
                            .get("MainDicomTags")
                            .and_then(|tags| tags.get("InstanceNumber"))
                            .map(|value| text_of(Some(value)))
                            .unwrap_or_default();
                        Some((id, number))
                    })
                    .collect();
                if !out.is_empty() {
                    out.sort_by_key(|(_, number)| number.parse::<i64>().unwrap_or(i64::MAX));
                    return out;
                }
            }
        }

        let mut out = Vec::new();
        for (index, instance_id) in ids.iter().enumerate() {
            let number = match self.client.instance(instance_id).await {
                Ok(instance) => instance
                    .get("MainDicomTags")
                    .and_then(|tags| tags.get("InstanceNumber"))
                    .map(|value| text_of(Some(value)))
                    .unwrap_or_default(),
                Err(_) => String::new(),
            };
            out.push((
                instance_id.clone(),
                if number.is_empty() {
                    (index + 1).to_string()
                } else {
                    number
                },
            ));
        }

        out
    }

    /// Metadata viewer satu seri: W/L awal, ukuran piksel, orientasi, jarak antar-slice.
    ///
    /// `slice_spacing` dihitung dari jarak posisi instance pertama & terakhir dibagi
    /// jumlah slice (mm), dengan fallback tag `SpacingBetweenSlices`/`SliceThickness`.
    async fn series_viewer_info(
        &self,
        first: Option<&str>,
        last: Option<&str>,
        count: usize,
    ) -> ViewerMeta {
        let mut meta = ViewerMeta::default();
        let Some(first) = first else {
            return meta;
        };
        let path = format!("/instances/{}/tags?simplify", encode(first));
        let Ok(tags) = self.client.json("GET", &path, None).await else {
            return meta;
        };

        meta.window_center = tags.get("WindowCenter").and_then(first_number);
        meta.window_width = tags.get("WindowWidth").and_then(first_number);
        meta.pixel_spacing = tags.get("PixelSpacing").and_then(first_pair);
        meta.orientation = tags.get("ImageOrientationPatient").and_then(six_numbers);
        meta.encapsulated_mime = encapsulated_mime_from_tags(&tags);

        meta.slice_spacing = self.slice_spacing(&tags, first, last, count).await;

        meta
    }

    /// Jarak antar-slice (mm). Posisi instance terakhir dipakai bila tersedia karena
    /// tag `SpacingBetweenSlices` sering tidak ada pada citra sekunder (MPR/rekon).
    async fn slice_spacing(
        &self,
        first_tags: &Value,
        first: &str,
        last: Option<&str>,
        count: usize,
    ) -> Option<f64> {
        if count > 1
            && let (Some(start), Some(last)) = (
                first_tags
                    .get("ImagePositionPatient")
                    .and_then(three_numbers),
                last,
            )
            && last != first
        {
            let path = format!("/instances/{}/tags?simplify", encode(last));
            if let Ok(tags) = self.client.json("GET", &path, None).await
                && let Some(end) = tags.get("ImagePositionPatient").and_then(three_numbers)
            {
                let distance = ((end[0] - start[0]).powi(2)
                    + (end[1] - start[1]).powi(2)
                    + (end[2] - start[2]).powi(2))
                .sqrt();
                if distance > 0.0 {
                    return Some(distance / (count - 1) as f64);
                }
            }
        }

        ["SpacingBetweenSlices", "SliceThickness"]
            .iter()
            .filter_map(|tag| first_tags.get(*tag).and_then(first_number))
            .find(|value| *value > 0.0)
    }

    /// Render satu instance menjadi JPEG (fallback PNG native bila DICOMweb menolak).
    pub async fn image_by_instance(
        &self,
        instance_id: &str,
        quality: u32,
    ) -> Result<RenderedImage, BridgeError> {
        if let Some(reference) = self.instance_ref(instance_id).await?
            && let Ok(content) = self
                .render_jpeg(
                    &reference.study_uid,
                    &reference.series_uid,
                    &reference.instance_uid,
                    quality,
                )
                .await
        {
            return Ok(RenderedImage {
                content,
                mime: MIME_JPEG.to_owned(),
                filename: format!("{instance_id}.jpg"),
                study_id: String::new(),
            });
        }

        Ok(RenderedImage {
            content: self.render_png(instance_id, None, None, None).await?,
            mime: MIME_PNG.to_owned(),
            filename: format!("{instance_id}.png"),
            study_id: String::new(),
        })
    }

    /// Render satu instance menjadi PNG dengan window/level opsional (viewer).
    pub async fn png_by_instance(
        &self,
        instance_id: &str,
        width: Option<u32>,
        window: Option<(f64, f64)>,
    ) -> Result<RenderedImage, BridgeError> {
        Ok(RenderedImage {
            content: self.render_png(instance_id, width, None, window).await?,
            mime: MIME_PNG.to_owned(),
            filename: format!("{instance_id}.png"),
            study_id: String::new(),
        })
    }

    async fn instance_ref(&self, instance_id: &str) -> Result<Option<InstanceRef>, BridgeError> {
        let instance = self
            .client
            .instance(instance_id)
            .await
            .map_err(BridgeError::from)?;
        let series_id = text_of(instance.get("ParentSeries"));
        if series_id.is_empty() {
            return Ok(None);
        }

        let series = self
            .client
            .series(&series_id)
            .await
            .map_err(BridgeError::from)?;
        let study_id = text_of(series.get("ParentStudy"));
        let study = if study_id.is_empty() {
            Value::Null
        } else {
            self.client
                .study(&study_id)
                .await
                .map_err(BridgeError::from)?
        };

        let study_uid = text_of(
            study
                .get("MainDicomTags")
                .and_then(|tags| tags.get("StudyInstanceUID")),
        );
        let series_uid = text_of(
            series
                .get("MainDicomTags")
                .and_then(|tags| tags.get("SeriesInstanceUID")),
        );
        let instance_uid = text_of(
            instance
                .get("MainDicomTags")
                .and_then(|tags| tags.get("SOPInstanceUID")),
        );
        if study_uid.is_empty() || series_uid.is_empty() || instance_uid.is_empty() {
            return Ok(None);
        }

        Ok(Some(InstanceRef {
            study_uid,
            series_uid,
            instance_uid,
            instance_id: instance_id.to_owned(),
            modality: String::new(),
        }))
    }

    /// Semua instance satu study dirender menjadi JPEG (default ber-watermark, kecuali US/ECG).
    pub async fn images_by_key(
        &mut self,
        key: &str,
        quality: u32,
        watermark: bool,
    ) -> Result<Vec<RenderedFile>, BridgeError> {
        let Some(study) = self.find_one_by_key(key).await? else {
            return Err(BridgeError::validation(format!(
                "Study tidak ditemukan untuk {key}"
            )));
        };

        let info = watermark_info(&study);
        let study_uid = text_of(
            study
                .get("MainDicomTags")
                .and_then(|tags| tags.get("StudyInstanceUID")),
        );

        let mut files = Vec::new();
        let mut index = 0usize;
        let mut used_names: Vec<String> = Vec::new();

        for (series_index, series_id) in array_of_strings(study.get("Series")).iter().enumerate() {
            let series = self
                .client
                .series(series_id)
                .await
                .map_err(BridgeError::from)?;
            let series_uid = text_of(
                series
                    .get("MainDicomTags")
                    .and_then(|tags| tags.get("SeriesInstanceUID")),
            );
            let series_no = series
                .get("MainDicomTags")
                .and_then(|tags| tags.get("SeriesNumber"))
                .and_then(scalar_str)
                .unwrap_or_else(|| "1".to_owned());
            let series_modality = text_of(
                series
                    .get("MainDicomTags")
                    .and_then(|tags| tags.get("Modality")),
            );
            let apply_watermark = watermark && watermark_allowed(&series_modality);

            for instance_id in array_of_strings(series.get("Instances")) {
                index += 1;
                let instance = self
                    .client
                    .instance(&instance_id)
                    .await
                    .map_err(BridgeError::from)?;
                let instance_uid = text_of(
                    instance
                        .get("MainDicomTags")
                        .and_then(|tags| tags.get("SOPInstanceUID")),
                );
                let instance_no = instance
                    .get("MainDicomTags")
                    .and_then(|tags| tags.get("InstanceNumber"))
                    .and_then(scalar_str)
                    .unwrap_or_else(|| index.to_string());

                let (mut content, mut extension) = match self
                    .render_jpeg(&study_uid, &series_uid, &instance_uid, quality)
                    .await
                {
                    Ok(content) => (content, "jpg".to_owned()),
                    Err(BridgeError { status: 404, .. }) => (
                        self.render_png(&instance_id, None, None, None).await?,
                        "png".to_owned(),
                    ),
                    Err(error) => return Err(error),
                };

                if apply_watermark {
                    content = watermark::apply_jpeg_async(content, info.clone(), quality)
                        .await
                        .map_err(BridgeError::internal)?;
                    extension = "jpg".to_owned();
                }

                let instance_number = instance_no.parse::<i64>().unwrap_or(index as i64);
                let name = unique_file_name(
                    &format!("{series_no}-{instance_number:03}.{extension}"),
                    &mut used_names,
                    index,
                    series_index + 1,
                    &extension,
                );

                files.push(RenderedFile { name, content });
            }
        }

        Ok(files)
    }

    /// Arsip ZIP berisi semua gambar JPEG satu study (satu folder = No. RM).
    pub async fn zip_jpeg_by_key(
        &mut self,
        key: &str,
        quality: u32,
        watermark: bool,
    ) -> Result<Option<JpegArchive>, BridgeError> {
        let files = self.images_by_key(key, quality, watermark).await?;
        if files.is_empty() {
            return Ok(None);
        }

        let patient_id = self
            .find_one_by_key(key)
            .await?
            .map(|study| {
                text_of(
                    study
                        .get("PatientMainDicomTags")
                        .and_then(|tags| tags.get("PatientID")),
                )
            })
            .unwrap_or_default();

        let folder = folder_name(&patient_id, key);
        let mut zip = ZipWriter::new();
        zip.add_directory(&folder);
        for file in &files {
            zip.add_file(&format!("{folder}/{}", file.name), &file.content);
        }

        Ok(Some(JpegArchive {
            content: zip.finish(),
            filename: format!("{folder}.zip"),
            folder,
        }))
    }

    /// Alirkan arsip DICOM satu study langsung dari Orthanc per potongan.
    pub async fn open_archive(&self, study_id: &str) -> Result<BinaryStream, BridgeError> {
        self.client
            .open_stream(&format!("/studies/{}/archive", encode(study_id)))
            .await
            .map_err(BridgeError::from)
    }

    pub async fn metadata(&self, instance_id: &str) -> Result<Map<String, Value>, BridgeError> {
        self.client
            .simplified_tags(instance_id)
            .await
            .map_err(BridgeError::from)
    }

    /// URL gambar satu instance (untuk dashboard).
    pub fn rendered_png_path(instance_id: &str, width: u32) -> String {
        with_query(
            &format!("/instances/{}/rendered", encode(instance_id)),
            &[("width", width.to_string())],
        )
    }
}

fn apply_watermark(
    image: RenderedImage,
    study: &Value,
    quality: u32,
) -> impl std::future::Future<Output = RenderedImage> {
    let info = watermark_info(study);
    let filename = format!("{}.jpg", image.filename.trim_end_matches(".png"));
    let study_id = image.study_id.clone();

    async move {
        match watermark::apply_jpeg_async(image.content.clone(), info, quality).await {
            Ok(content) => RenderedImage {
                content,
                mime: MIME_JPEG.to_owned(),
                filename,
                study_id,
            },
            Err(_) => image,
        }
    }
}

fn watermark_allowed(modality: &str) -> bool {
    !NO_WATERMARK_MODALITIES.contains(&modality.trim().to_uppercase().as_str())
}

fn watermark_info(study: &Value) -> WatermarkInfo {
    let tags = study.get("MainDicomTags");
    let patient = study.get("PatientMainDicomTags");
    let date = text_of(tags.and_then(|tags| tags.get("StudyDate")));
    let formatted_date = if date.len() == 8 {
        format!("{}/{}/{}", &date[6..8], &date[4..6], &date[0..4])
    } else {
        date
    };

    WatermarkInfo {
        name: text_of(patient.and_then(|tags| tags.get("PatientName"))),
        pid: text_of(patient.and_then(|tags| tags.get("PatientID"))),
        sex: text_of(patient.and_then(|tags| tags.get("PatientSex"))),
        date: formatted_date,
        desc: text_of(tags.and_then(|tags| tags.get("StudyDescription"))),
        institution: text_of(tags.and_then(|tags| tags.get("InstitutionName"))),
        physician: text_of(tags.and_then(|tags| tags.get("ReferringPhysicianName"))),
    }
}

fn file_base(study: &Value, fallback: &str) -> String {
    let accession = text_of(
        study
            .get("MainDicomTags")
            .and_then(|tags| tags.get("AccessionNumber")),
    );
    if !accession.is_empty() {
        return accession;
    }

    let patient_id = text_of(
        study
            .get("PatientMainDicomTags")
            .and_then(|tags| tags.get("PatientID")),
    );
    if !patient_id.is_empty() {
        return patient_id;
    }

    fallback.to_owned()
}

fn folder_name(patient_id: &str, fallback: &str) -> String {
    let source = if patient_id.is_empty() {
        fallback
    } else {
        patient_id
    };
    let cleaned: String = source
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('_').to_owned();

    if trimmed.is_empty() {
        fallback.to_owned()
    } else {
        trimmed
    }
}

fn unique_file_name(
    name: &str,
    used: &mut Vec<String>,
    index: usize,
    series_index: usize,
    extension: &str,
) -> String {
    if !used
        .iter()
        .any(|existing| existing.eq_ignore_ascii_case(name))
    {
        used.push(name.to_owned());

        return name.to_owned();
    }

    let base = name.rsplit_once('.').map(|(base, _)| base).unwrap_or(name);
    let mut candidate = format!("{base}-s{series_index}-{index:03}.{extension}");
    let mut counter = 2;
    while used.iter().any(|existing| existing == &candidate) {
        candidate = format!("{base}-s{series_index}-{index:03}-{counter}.{extension}");
        counter += 1;
    }
    used.push(candidate.clone());

    candidate
}

fn modality_dates(studies: &[Value], date: Option<&str>) -> Vec<String> {
    if let Some(date) = date.filter(|value| !value.is_empty()) {
        return vec![date.to_owned()];
    }

    let mut days = Vec::new();
    for study in studies {
        let day = text_of(
            study
                .get("MainDicomTags")
                .and_then(|tags| tags.get("StudyDate")),
        );
        if day.len() == 8 && day.chars().all(|c| c.is_ascii_digit()) && !days.contains(&day) {
            days.push(day);
            if days.len() >= MODALITY_DATE_MAX {
                break;
            }
        }
    }

    days
}

fn sort_by_study_time_desc(mut studies: Vec<Value>) -> Vec<Value> {
    studies.sort_by(|a, b| {
        let key = |study: &Value| {
            let tags = study.get("MainDicomTags");
            format!(
                "{}{}",
                text_of(tags.and_then(|tags| tags.get("StudyDate"))),
                text_of(tags.and_then(|tags| tags.get("StudyTime")))
            )
        };

        key(b).cmp(&key(a))
    });

    studies
}

fn add_one_day(date: &str) -> String {
    if date.len() != 8 {
        return date.to_owned();
    }
    let Ok(year) = date[0..4].parse::<i32>() else {
        return date.to_owned();
    };
    let Ok(month) = date[4..6].parse::<u32>() else {
        return date.to_owned();
    };
    let Ok(day) = date[6..8].parse::<u32>() else {
        return date.to_owned();
    };

    let mut year = year;
    let mut month = month;
    let mut day = day + 1;
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let month_days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if leap {
                29
            } else {
                28
            }
        }
        _ => 31,
    };
    if day > month_days {
        day = 1;
        month += 1;
        if month > 12 {
            month = 1;
            year += 1;
        }
    }

    format!("{year:04}{month:02}{day:02}")
}

pub fn is_dicom_uid(value: &str) -> bool {
    value.contains('.')
        && value.chars().all(|c| c.is_ascii_digit() || c == '.')
        && !value.starts_with('.')
        && !value.ends_with('.')
}

pub fn is_orthanc_id(value: &str) -> bool {
    let parts: Vec<&str> = value.split('-').collect();

    parts.len() == 5
        && parts
            .iter()
            .all(|part| part.len() == 8 && part.chars().all(|c| c.is_ascii_hexdigit()))
}

pub fn query_one(key: &str, value: &str) -> Map<String, Value> {
    let mut query = Map::new();
    query.insert(key.to_owned(), Value::String(value.to_owned()));

    query
}

/// Apakah study memiliki modalitas tertentu (mendukung nilai gabungan seperti `DX/US`).
pub fn modality_has(study: &Value, code: &str) -> bool {
    let value = study
        .get("MainDicomTags")
        .and_then(|tags| tags.get("Modality"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_uppercase();

    value.split('/').any(|part| part.trim() == code)
}

/// StationName study (diisi `attach_modalities`) sama dengan nama stasiun alat?
pub fn station_matches(study: &Value, station: &str) -> bool {
    let wanted = station.trim();
    if wanted.is_empty() {
        return false;
    }

    study
        .get("MainDicomTags")
        .and_then(|tags| tags.get("StationName"))
        .and_then(Value::as_str)
        .map(|value| value.trim().eq_ignore_ascii_case(wanted))
        .unwrap_or(false)
}

/// Metadata viewer satu seri (W/L awal, ukuran piksel, orientasi, jarak slice).
#[derive(Default)]
pub struct ViewerMeta {
    pub window_center: Option<f64>,
    pub window_width: Option<f64>,
    pub pixel_spacing: Option<[f64; 2]>,
    pub orientation: Option<[f64; 6]>,
    pub slice_spacing: Option<f64>,
    pub encapsulated_mime: Option<String>,
}

/// MIME dokumen yang di-encapsulate (`0042,0012`) bila instance memiliki
/// `EncapsulatedDocument` (`0042,0011`), mis. laporan EKG Philips (`application/pdf`).
pub fn encapsulated_mime_from_tags(tags: &Value) -> Option<String> {
    let mime = text_of(tags.get("MIMETypeOfEncapsulatedDocument"));
    if !mime.is_empty() {
        return Some(mime);
    }

    tags.get("EncapsulatedDocument")
        .map(|_| MIME_PDF.to_owned())
}

pub fn text_of(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.trim().to_owned(),
        Some(Value::Number(number)) => number.to_string(),
        Some(Value::Bool(flag)) => flag.to_string(),
        _ => String::new(),
    }
}

fn scalar_str(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

/// Angka pertama dari tag DICOM (string `"50"`, `"50\\100"`, angka, atau array).
fn first_number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text
            .split('\\')
            .next()
            .and_then(|part| part.trim().parse::<f64>().ok()),
        Value::Array(items) => items.first().and_then(first_number),
        _ => None,
    }
}

/// Deret angka dari tag DICOM multi-nilai (`"a\\b\\c"`) atau array JSON.
fn number_list(value: &Value) -> Vec<f64> {
    match value {
        Value::String(text) => text
            .split('\\')
            .filter_map(|part| part.trim().parse::<f64>().ok())
            .collect(),
        Value::Array(items) => items.iter().filter_map(first_number).collect(),
        Value::Number(number) => number.as_f64().into_iter().collect(),
        _ => Vec::new(),
    }
}

/// Dua angka pertama (mis. `PixelSpacing` = `0.5\\0.5`).
fn first_pair(value: &Value) -> Option<[f64; 2]> {
    let parts: Vec<f64> = match value {
        Value::String(text) => text
            .split('\\')
            .filter_map(|part| part.trim().parse::<f64>().ok())
            .collect(),
        Value::Array(items) => items.iter().filter_map(first_number).collect(),
        _ => Vec::new(),
    };

    match parts.as_slice() {
        [first, second, ..] => Some([*first, *second]),
        [only] => Some([*only, *only]),
        [] => None,
    }
}

/// Tiga angka pertama (mis. `ImagePositionPatient`).
fn three_numbers(value: &Value) -> Option<[f64; 3]> {
    match number_list(value).as_slice() {
        [a, b, c, ..] => Some([*a, *b, *c]),
        _ => None,
    }
}

/// Enam angka (mis. `ImageOrientationPatient` = row/col direction cosines).
fn six_numbers(value: &Value) -> Option<[f64; 6]> {
    match number_list(value).as_slice() {
        [a, b, c, d, e, f, ..] => Some([*a, *b, *c, *d, *e, *f]),
        _ => None,
    }
}

fn array_of_strings(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| match item {
                Value::String(text) => Some(text.clone()),
                Value::Number(number) => Some(number.to_string()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        encapsulated_mime_from_tags, first_number, first_pair, six_numbers, three_numbers,
    };
    use serde_json::json;

    #[test]
    fn encapsulated_pdf_detected_from_simplified_tags() {
        assert_eq!(
            encapsulated_mime_from_tags(&json!({
                "EncapsulatedDocument": null,
                "MIMETypeOfEncapsulatedDocument": "application/pdf"
            })),
            Some("application/pdf".to_owned())
        );
        assert_eq!(
            encapsulated_mime_from_tags(&json!({"EncapsulatedDocument": null})),
            Some("application/pdf".to_owned())
        );
        assert_eq!(
            encapsulated_mime_from_tags(&json!({"WindowCenter": "40"})),
            None
        );
    }

    #[test]
    fn window_tags_accept_string_and_number() {
        assert_eq!(first_number(&json!("50")), Some(50.0));
        assert_eq!(first_number(&json!("50\\100")), Some(50.0));
        assert_eq!(first_number(&json!(40)), Some(40.0));
        assert_eq!(first_number(&json!([-600, 40])), Some(-600.0));
        assert_eq!(first_number(&json!("abc")), None);
    }

    #[test]
    fn pixel_spacing_reads_two_components() {
        assert_eq!(first_pair(&json!("0.5\\0.7")), Some([0.5, 0.7]));
        assert_eq!(first_pair(&json!([0.5, 0.7])), Some([0.5, 0.7]));
        assert_eq!(first_pair(&json!("0.5")), Some([0.5, 0.5]));
        assert_eq!(first_pair(&json!("")), None);
    }

    #[test]
    fn orientation_and_position_parse_multi_values() {
        assert_eq!(
            six_numbers(&json!("1\\0\\0\\0\\1\\0")),
            Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0])
        );
        assert_eq!(
            three_numbers(&json!("-91.15\\-264.7\\-480.4")),
            Some([-91.15, -264.7, -480.4])
        );
        assert_eq!(six_numbers(&json!("1\\0\\0")), None);
        assert_eq!(three_numbers(&json!("")), None);
    }
}
