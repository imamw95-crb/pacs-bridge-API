/// Helper format PatientName (lihat `src/PatientName.php`).
///
/// Modalitas DX memotong PatientName pada karakter koma, sehingga gelar digabung tanpa koma:
/// `TARYA BIN WARDI TN`.
pub fn safe(name: &str, title: &str) -> String {
    let clean_name = normalize(name);
    let clean_title = normalize_title(title);

    if clean_title.is_empty()
        || clean_name
            .to_uppercase()
            .ends_with(&clean_title.to_uppercase())
    {
        return clean_name;
    }

    format!("{clean_name} {clean_title}")
}

/// Format PN terstruktur (komponen suffix): `TARYA BIN WARDI^^^^TN`.
pub fn with_suffix(name: &str, title: &str) -> String {
    format!("{}^^^^{}", normalize(name), normalize_title(title))
}

fn normalize(name: &str) -> String {
    let replaced: String = name
        .chars()
        .map(|c| if matches!(c, ',' | '^' | '_') { ' ' } else { c })
        .collect();
    replaced.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn normalize_title(title: &str) -> String {
    let replaced: String = title
        .chars()
        .map(|c| if matches!(c, ',' | '^') { ' ' } else { c })
        .collect();

    replaced
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_uppercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gelar_digabung_tanpa_koma() {
        assert_eq!(safe("TARYA BIN WARDI", "Tn"), "TARYA BIN WARDI TN");
        assert_eq!(safe("AYOM BT ONIN, NY", ""), "AYOM BT ONIN NY");
    }

    #[test]
    fn gelar_tidak_diulang() {
        assert_eq!(safe("TARYA BIN WARDI TN", "tn"), "TARYA BIN WARDI TN");
    }
}
