/// Pembuat arsip ZIP minimal (metode "store"), port dari `src/ZipWriter.php`.
pub struct ZipWriter {
    local: Vec<u8>,
    central: Vec<u8>,
    count: u16,
    dos_time: u16,
    dos_date: u16,
}

impl ZipWriter {
    pub fn new() -> Self {
        let (year, month, day, hour, minute, second) = crate::pacs::audit::local_parts();
        let dos_time = ((hour as u16) << 11) | ((minute as u16) << 5) | ((second as u16) / 2);
        let dos_date =
            (((year as u16).saturating_sub(1980)) << 9) | ((month as u16) << 5) | (day as u16);

        Self {
            local: Vec::new(),
            central: Vec::new(),
            count: 0,
            dos_time,
            dos_date,
        }
    }

    pub fn add_file(&mut self, name: &str, content: &[u8]) {
        let name = name.replace('\\', "/");
        let name = name.trim_start_matches('/');
        let crc = crc32fast::hash(content);
        let size = content.len() as u32;
        let offset = self.local.len() as u32;
        let name_bytes = name.as_bytes();

        // Local file header
        push_u32(&mut self.local, 0x0403_4b50);
        push_u16(&mut self.local, 20);
        push_u16(&mut self.local, 0);
        push_u16(&mut self.local, 0);
        push_u16(&mut self.local, self.dos_time);
        push_u16(&mut self.local, self.dos_date);
        push_u32(&mut self.local, crc);
        push_u32(&mut self.local, size);
        push_u32(&mut self.local, size);
        push_u16(&mut self.local, name_bytes.len() as u16);
        push_u16(&mut self.local, 0);
        self.local.extend_from_slice(name_bytes);
        self.local.extend_from_slice(content);

        // Central directory header
        push_u32(&mut self.central, 0x0201_4b50);
        push_u16(&mut self.central, 20);
        push_u16(&mut self.central, 20);
        push_u16(&mut self.central, 0);
        push_u16(&mut self.central, 0);
        push_u16(&mut self.central, self.dos_time);
        push_u16(&mut self.central, self.dos_date);
        push_u32(&mut self.central, crc);
        push_u32(&mut self.central, size);
        push_u32(&mut self.central, size);
        push_u16(&mut self.central, name_bytes.len() as u16);
        push_u16(&mut self.central, 0);
        push_u16(&mut self.central, 0);
        push_u16(&mut self.central, 0);
        push_u16(&mut self.central, 0);
        push_u32(&mut self.central, 0);
        push_u32(&mut self.central, offset);
        self.central.extend_from_slice(name_bytes);

        self.count += 1;
    }

    /// Tambahkan folder kosong agar terlihat sebagai direktori di alat ekstrak.
    pub fn add_directory(&mut self, name: &str) {
        self.add_file(&format!("{}/", name.trim_end_matches('/')), &[]);
    }

    pub fn finish(self) -> Vec<u8> {
        let cd_offset = self.local.len() as u32;
        let cd_size = self.central.len() as u32;

        let mut out = self.local;
        out.extend_from_slice(&self.central);
        push_u32(&mut out, 0x0605_4b50);
        push_u16(&mut out, 0);
        push_u16(&mut out, 0);
        push_u16(&mut out, self.count);
        push_u16(&mut out, self.count);
        push_u32(&mut out, cd_size);
        push_u32(&mut out, cd_offset);
        push_u16(&mut out, 0);

        out
    }
}

impl Default for ZipWriter {
    fn default() -> Self {
        Self::new()
    }
}

fn push_u16(target: &mut Vec<u8>, value: u16) {
    target.extend_from_slice(&value.to_le_bytes());
}

fn push_u32(target: &mut Vec<u8>, value: u32) {
    target.extend_from_slice(&value.to_le_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arsip_memuat_local_header_dan_central_directory() {
        let mut zip = ZipWriter::new();
        zip.add_directory("RM-1");
        zip.add_file("RM-1/1-001.jpg", b"contoh");
        let bytes = zip.finish();

        assert_eq!(&bytes[0..4], &0x0403_4b50u32.to_le_bytes());
        assert!(bytes.windows(4).any(|w| w == 0x0201_4b50u32.to_le_bytes()));
        assert_eq!(
            &bytes[bytes.len() - 22..bytes.len() - 18],
            &0x0605_4b50u32.to_le_bytes()
        );
        assert!(bytes.windows(5).any(|w| w == b"RM-1/"));
    }
}
