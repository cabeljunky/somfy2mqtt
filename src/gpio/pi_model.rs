//! Raspberry Pi model detection. The Pi 5 (and the other BCM2712 boards)
//! route the GPIO header through the RP1 southbridge, which pigpio cannot
//! drive — those boards use the GPIO character device instead.

#[cfg(target_os = "linux")]
use std::path::PathBuf;

pub const PI5_MODEL_MARKERS: [&str; 2] = ["Pi 5", "Compute Module 5"];
/// /proc/cpuinfo revision bits 12-15 for the Pi 5 SoC
pub const BCM2712_PROCESSOR_ID: u32 = 4;
pub const RP1_GPIOCHIP_LABEL: &str = "pinctrl-rp1";
/// The labels of the gpiochip of the 40-pin header: Pi 5 (RP1), Pi 4
/// (BCM2711), Pi 1-3 and Zero (BCM2835 driver, also for the BCM2836/7).
pub const HEADER_GPIOCHIP_LABELS: [&str; 3] = [RP1_GPIOCHIP_LABEL, "pinctrl-bcm2711", "pinctrl-bcm2835"];
/// Without a known label: older Pi 5 kernels used gpiochip4, newer ones and
/// every other Pi gpiochip0.
pub const LEGACY_RP1_GPIOCHIPS: [u32; 2] = [4, 0];
pub const DEFAULT_GPIOCHIPS: [u32; 1] = [0];

/// Board name from the device tree, or `None` when it is not readable
/// (e.g. in containers that do not bind-mount /proc/device-tree).
pub fn read_device_tree_model() -> Option<String> {
    let raw = std::fs::read("/proc/device-tree/model").ok()?;
    let model = String::from_utf8_lossy(&raw).replace('\0', "").trim().to_string();
    Some(model).filter(|m| !m.is_empty())
}

pub fn model_is_pi5(model: &str) -> bool {
    PI5_MODEL_MARKERS.iter().any(|m| model.contains(m))
}

/// Whether a /proc/cpuinfo revision code identifies a BCM2712 board.
pub fn revision_is_pi5(revision: u32) -> bool {
    if revision & (1 << 23) == 0 {
        return false; // old-style code: pre-Pi 2 board
    }
    ((revision >> 12) & 0xF) == BCM2712_PROCESSOR_ID
}

pub fn cpuinfo_is_pi5() -> bool {
    let Ok(text) = std::fs::read_to_string("/proc/cpuinfo") else {
        return false;
    };
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Revision") {
            let value = rest.split_once(':').map(|(_, v)| v.trim()).unwrap_or("");
            return u32::from_str_radix(value, 16).map(revision_is_pi5).unwrap_or(false);
        }
    }
    false
}

/// Sorted numbers of the /dev/gpiochipN devices present.
#[cfg(target_os = "linux")]
pub fn list_gpiochips() -> Vec<u32> {
    let mut chips: Vec<u32> = std::fs::read_dir("/dev")
        .map(|entries| {
            entries
                .filter_map(|e| e.ok())
                .filter_map(|e| {
                    e.file_name().to_str().and_then(|n| n.strip_prefix("gpiochip")).and_then(|n| n.parse().ok())
                })
                .collect()
        })
        .unwrap_or_default();
    chips.sort_unstable();
    chips
}

#[cfg(target_os = "linux")]
pub fn read_gpiochip_label(chip: u32) -> Option<String> {
    let chip = gpiocdev::chip::Chip::from_path(format!("/dev/gpiochip{chip}")).ok()?;
    chip.info().ok().map(|i| i.label)
}

/// The gpiochip driving the Pi 5 header (RP1). The kernel numbers chips
/// dynamically (gpiochip4, gpiochip0, even gpiochip15 — issue #181), but the
/// label is stable.
#[cfg(target_os = "linux")]
pub fn find_rp1_gpiochip() -> Option<u32> {
    list_gpiochips().into_iter().find(|&chip| read_gpiochip_label(chip).as_deref() == Some(RP1_GPIOCHIP_LABEL))
}

/// The gpiochip of the header among `(number, label)` of the chips present,
/// on any Pi; `None` when no label is known.
pub fn pick_header_chip(chips: &[(u32, String)]) -> Option<u32> {
    HEADER_GPIOCHIP_LABELS.iter().find_map(|label| chips.iter().find(|(_, l)| l == label).map(|&(chip, _)| chip))
}

/// gpiochips to try, in order, for the local header.
#[cfg(target_os = "linux")]
pub fn header_chip_candidates() -> Vec<PathBuf> {
    let present: Vec<(u32, String)> =
        list_gpiochips().into_iter().filter_map(|chip| read_gpiochip_label(chip).map(|l| (chip, l))).collect();
    let chips = match pick_header_chip(&present) {
        Some(chip) => vec![chip],
        None if detect_pi5() => LEGACY_RP1_GPIOCHIPS.to_vec(),
        None => DEFAULT_GPIOCHIPS.to_vec(),
    };
    chips.into_iter().map(|c| PathBuf::from(format!("/dev/gpiochip{c}"))).collect()
}

/// Whether an RP1 gpiochip is present. Without the label, checks that
/// /dev/gpiochip4 is a chip of its own: Bookworm ships a /dev/gpiochip4
/// compatibility symlink to gpiochip0 on older boards (issue #180).
#[cfg(target_os = "linux")]
pub fn has_rp1_gpiochip() -> bool {
    use std::os::unix::fs::MetadataExt;
    if find_rp1_gpiochip().is_some() {
        return true;
    }
    let Ok(rp1) = std::fs::metadata("/dev/gpiochip4") else {
        return false;
    };
    match std::fs::metadata("/dev/gpiochip0") {
        Ok(soc) => rp1.rdev() != soc.rdev(),
        Err(_) => true,
    }
}

#[cfg(not(target_os = "linux"))]
pub fn has_rp1_gpiochip() -> bool {
    false
}

pub fn detect_pi5() -> bool {
    if let Some(model) = read_device_tree_model() {
        // The device tree knows exactly which board this is — trust it.
        return model_is_pi5(&model);
    }
    if cpuinfo_is_pi5() {
        return true;
    }
    has_rp1_gpiochip()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_and_revision_detection() {
        assert!(model_is_pi5("Raspberry Pi 5 Model B Rev 1.0"));
        assert!(model_is_pi5("Raspberry Pi Compute Module 5 Rev 1.0"));
        assert!(!model_is_pi5("Raspberry Pi 4 Model B Rev 1.4"));
        assert!(revision_is_pi5(0xd04170)); // Pi 5 8GB
        assert!(!revision_is_pi5(0xc03114)); // Pi 4
        assert!(!revision_is_pi5(0x0010)); // old-style code
    }

    #[test]
    fn finds_the_header_chip_of_every_pi() {
        let chips = |list: &[(u32, &str)]| list.iter().map(|&(n, l)| (n, l.to_string())).collect::<Vec<_>>();
        // Pi 5: the RP1, not the chips of the SoC
        let pi5 = chips(&[(0, "gpio-brcmstb@107d508500"), (4, "pinctrl-rp1"), (10, "gpio-brcmstb@107d517c00")]);
        assert_eq!(pick_header_chip(&pi5), Some(4));
        assert_eq!(pick_header_chip(&chips(&[(1, "raspberrypi-exp-gpio"), (0, "pinctrl-bcm2711")])), Some(0)); // Pi 4
        assert_eq!(pick_header_chip(&chips(&[(0, "pinctrl-bcm2835"), (1, "raspberrypi-exp-gpio")])), Some(0)); // Pi 3
        assert_eq!(pick_header_chip(&chips(&[(0, "gpio-mockup-A")])), None);
    }
}
