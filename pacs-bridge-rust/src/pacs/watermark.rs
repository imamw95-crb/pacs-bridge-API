use std::sync::OnceLock;

use ab_glyph::{Font, FontRef, PxScale, ScaleFont, point};
use image::RgbImage;

const TEXT_COLOR: (u8, u8, u8) = (255, 152, 0);

/// Identitas pasien untuk watermark.
#[derive(Debug, Clone, Default)]
pub struct WatermarkInfo {
    pub name: String,
    pub pid: String,
    pub sex: String,
    pub date: String,
    pub desc: String,
    pub institution: String,
    pub physician: String,
}

/// Watermark identitas pasien pada gambar hasil render Orthanc (orange, kiri identitas + kanan institusi).
pub fn apply_jpeg(bytes: &[u8], info: &WatermarkInfo, quality: u32) -> Result<Vec<u8>, String> {
    let font_data = font_data()?;
    let font = FontRef::try_from_slice(font_data).map_err(|error| error.to_string())?;

    let mut image = image::load_from_memory(bytes)
        .map_err(|error| format!("Gambar tidak dapat dibaca untuk watermark: {error}"))?
        .to_rgb8();
    let (width, height) = image.dimensions();

    let name = if info.name.trim().is_empty() {
        "(TANPA NAMA)".to_owned()
    } else {
        info.name.trim().to_uppercase()
    };
    let sex = info.sex.trim().to_uppercase();
    let date = info.date.trim();
    let desc = info.desc.trim();
    let rm = info.pid.trim();

    let left: Vec<String> = [
        join(&[&name, &sex, date]),
        join(&[desc, date]),
        if rm.is_empty() {
            String::new()
        } else {
            format!("No. RM: {rm}")
        },
    ]
    .into_iter()
    .filter(|line| !line.is_empty())
    .collect();

    let right: Vec<String> = [info.institution.trim(), info.physician.trim()]
        .into_iter()
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect();

    let font_size = ((width as f32) * 0.0165).round().max(11.0);
    let pad_x = ((width as f32) * 0.012).round() as i32;
    let pad_y = ((height as f32) * 0.01).round() as i32;
    let line_height = (font_size * 1.5).round() as i32;
    let shift = ((font_size / 16.0).round() as i32).max(1);

    let scale = PxScale::from(font_size);

    for (index, line) in left.iter().enumerate() {
        let baseline = pad_y + font_size as i32 + index as i32 * line_height;
        draw_text(
            &mut image,
            &font,
            scale,
            line,
            pad_x + shift,
            baseline + shift,
            (0, 0, 0),
            200,
        );
        draw_text(
            &mut image, &font, scale, line, pad_x, baseline, TEXT_COLOR, 255,
        );
    }

    for (index, line) in right.iter().enumerate() {
        let text_width = measure(&font, scale, line).round() as i32;
        let x = width as i32 - pad_x - text_width;
        let baseline = pad_y + font_size as i32 + index as i32 * line_height;
        draw_text(
            &mut image,
            &font,
            scale,
            line,
            x + shift,
            baseline + shift,
            (0, 0, 0),
            200,
        );
        draw_text(&mut image, &font, scale, line, x, baseline, TEXT_COLOR, 255);
    }

    let mut out = Vec::new();
    jpeg_encoder::Encoder::new(&mut out, quality.clamp(1, 100) as u8)
        .encode(
            image.as_raw(),
            image.width() as u16,
            image.height() as u16,
            jpeg_encoder::ColorType::Rgb,
        )
        .map_err(|error| format!("Gagal menulis JPEG: {error}"))?;

    Ok(out)
}

fn join(parts: &[&str]) -> String {
    parts
        .iter()
        .filter(|part| !part.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(", ")
}

fn measure(font: &FontRef<'_>, scale: PxScale, text: &str) -> f32 {
    let scaled = font.as_scaled(scale);
    let mut width = 0.0;
    let mut previous = None;

    for character in text.chars() {
        let glyph_id = font.glyph_id(character);
        if let Some(previous_id) = previous {
            width += scaled.kern(previous_id, glyph_id);
        }
        width += scaled.h_advance(glyph_id);
        previous = Some(glyph_id);
    }

    width
}

#[allow(clippy::too_many_arguments)]
fn draw_text(
    image: &mut RgbImage,
    font: &FontRef<'_>,
    scale: PxScale,
    text: &str,
    x: i32,
    baseline: i32,
    color: (u8, u8, u8),
    alpha: u8,
) {
    let scaled = font.as_scaled(scale);
    let mut caret = x as f32;
    let mut previous = None;

    for character in text.chars() {
        let glyph_id = font.glyph_id(character);
        if let Some(previous_id) = previous {
            caret += scaled.kern(previous_id, glyph_id);
        }
        previous = Some(glyph_id);

        let glyph = glyph_id.with_scale_and_position(scale, point(caret, baseline as f32));
        if let Some(outlined) = font.outline_glyph(glyph) {
            let bounds = outlined.px_bounds();
            outlined.draw(|gx, gy, coverage| {
                let px = bounds.min.x as i32 + gx as i32;
                let py = bounds.min.y as i32 + gy as i32;
                blend(image, px, py, color, (coverage * alpha as f32) as u8);
            });
        }

        caret += scaled.h_advance(glyph_id);
    }
}

fn blend(image: &mut RgbImage, x: i32, y: i32, color: (u8, u8, u8), alpha: u8) {
    if x < 0 || y < 0 {
        return;
    }
    let (width, height) = image.dimensions();
    if x as u32 >= width || y as u32 >= height {
        return;
    }

    let pixel = image.get_pixel_mut(x as u32, y as u32);
    let ratio = u16::from(alpha);
    let inverse = 255 - ratio;
    pixel[0] = ((u16::from(color.0) * ratio + u16::from(pixel[0]) * inverse) / 255) as u8;
    pixel[1] = ((u16::from(color.1) * ratio + u16::from(pixel[1]) * inverse) / 255) as u8;
    pixel[2] = ((u16::from(color.2) * ratio + u16::from(pixel[2]) * inverse) / 255) as u8;
}

fn font_data() -> Result<&'static [u8], String> {
    static FONT: OnceLock<Vec<u8>> = OnceLock::new();

    if let Some(data) = FONT.get() {
        return Ok(data);
    }

    let mut candidates: Vec<String> = Vec::new();
    if let Ok(path) = std::env::var("PACS_WATERMARK_FONT")
        && !path.is_empty()
    {
        candidates.push(path);
    }
    candidates.extend(
        [
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "C:\\Windows\\Fonts\\segoeuib.ttf",
            "C:\\Windows\\Fonts\\segoeui.ttf",
            "C:\\Windows\\Fonts\\arialbd.ttf",
            "C:\\Windows\\Fonts\\arial.ttf",
            "/Library/Fonts/Arial Bold.ttf",
            "/Library/Fonts/Arial.ttf",
        ]
        .map(str::to_owned),
    );

    for path in candidates {
        if let Ok(data) = std::fs::read(&path) {
            let _ = FONT.set(data);

            return FONT
                .get()
                .map(Vec::as_slice)
                .ok_or_else(|| "Font TTF untuk watermark tidak dapat dimuat".to_owned());
        }
    }

    Err("Font TTF untuk watermark tidak ditemukan (set PACS_WATERMARK_FONT)".to_owned())
}

/// Apakah watermark tersedia di server (font TTF ditemukan).
pub fn available() -> bool {
    font_data().is_ok()
}

/// Versi async: decode/render/encode JPEG adalah kerja CPU berat, jadi dijalankan di blocking pool
/// agar worker async tetap melayani request lain (terutama untuk ZIP JPG banyak gambar).
pub async fn apply_jpeg_async(
    bytes: Vec<u8>,
    info: WatermarkInfo,
    quality: u32,
) -> Result<Vec<u8>, String> {
    tokio::task::spawn_blocking(move || apply_jpeg(&bytes, &info, quality))
        .await
        .map_err(|error| format!("Watermark gagal dijalankan: {error}"))?
}
