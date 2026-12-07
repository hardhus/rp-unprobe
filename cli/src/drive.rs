//! Finds the BOOTSEL mass storage drive (the one with `INFO_UF2.TXT`).

use std::fs;
use std::path::PathBuf;

pub struct BootDrive {
    pub root: PathBuf,
    /// The `Model:` line, e.g. "Raspberry Pi RP2350"
    pub model: String,
    /// The RP2040 boot ROM calls itself "Raspberry Pi RP2" / "RPI-RP2", without "2040".
    pub rp2040: bool,
}

fn candidates() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if cfg!(windows) {
        for letter in b'C'..=b'Z' {
            roots.push(PathBuf::from(format!("{}:\\", letter as char)));
        }
    } else {
        let user = std::env::var("USER").unwrap_or_default();
        let parents = [
            format!("/media/{user}"),
            format!("/run/media/{user}"),
            "/media".to_string(),
            "/Volumes".to_string(),
        ];
        for parent in parents {
            if let Ok(entries) = fs::read_dir(parent) {
                roots.extend(entries.flatten().map(|e| e.path()));
            }
        }
    }
    roots
}

/// The first mounted RP2040/RP2350 BOOTSEL drive.
pub fn find() -> Option<BootDrive> {
    candidates().into_iter().find_map(|root| {
        let info = fs::read_to_string(root.join("INFO_UF2.TXT")).ok()?;
        from_info(root, &info)
    })
}

/// A BOOTSEL drive from its `INFO_UF2.TXT`; `None` for other UF2 bootloaders.
fn from_info(root: PathBuf, info: &str) -> Option<BootDrive> {
    let rp2040 = info.contains("RPI-RP2") || info.contains("RP2040");
    if !(rp2040 || info.contains("RP2350")) {
        return None;
    }
    let model = info
        .lines()
        .find_map(|l| l.strip_prefix("Model:"))
        .unwrap_or("")
        .trim()
        .to_string();
    Some(BootDrive {
        root,
        model,
        rp2040,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rp2040_boot_rom() {
        let info = "UF2 Bootloader v3.0\r\nModel: Raspberry Pi RP2\r\nBoard-ID: RPI-RP2\r\n";
        let d = from_info(PathBuf::from("E:\\"), info).unwrap();
        assert!(d.rp2040);
        assert_eq!(d.model, "Raspberry Pi RP2");
    }

    #[test]
    fn rp2350_boot_rom() {
        let info = "UF2 Bootloader v1.0\r\nModel: Raspberry Pi RP2350\r\nBoard-ID: RP2350\r\n";
        let d = from_info(PathBuf::from("/media/u/RP2350"), info).unwrap();
        assert!(!d.rp2040);
        assert_eq!(d.model, "Raspberry Pi RP2350");
        assert_eq!(d.root, PathBuf::from("/media/u/RP2350"));
    }

    #[test]
    fn other_uf2_bootloaders_are_ignored() {
        let info =
            "UF2 Bootloader 0.9.2\r\nModel: Adafruit Feather nRF52840\r\nBoard-ID: nRF52840\r\n";
        assert!(from_info(PathBuf::from("F:\\"), info).is_none());
    }
}
