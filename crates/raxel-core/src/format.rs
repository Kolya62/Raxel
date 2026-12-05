// SPDX-License-Identifier: GPL-3.0-or-later

//! Human-readable sizes.

/// Formats a byte count with binary multiples and Russian/English-neutral units
/// supplied by the caller (e.g. `["Б", "КБ", "МБ", "ГБ", "ТБ"]`).
pub fn size(bytes: u64, units: &[&str; 5]) -> String {
    let mut v = bytes as f64;
    let mut i = 0;
    while v >= 1024.0 && i < units.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{bytes} {}", units[0])
    } else if v >= 100.0 {
        format!("{v:.0} {}", units[i])
    } else if v >= 10.0 {
        format!("{v:.1} {}", units[i])
    } else {
        format!("{v:.2} {}", units[i])
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn sizes() {
        let u = ["B", "KB", "MB", "GB", "TB"];
        assert_eq!(super::size(512, &u), "512 B");
        assert_eq!(super::size(1536, &u), "1.50 KB");
        assert_eq!(super::size(1_610_612_736, &u), "1.50 GB");
    }
}
