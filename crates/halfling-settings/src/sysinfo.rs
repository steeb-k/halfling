//! Basic facts about the computer, for the About page. Everything is read
//! without root; what cannot be read is left out.

use std::fs;
use std::path::Path;

use gtk::gio;
use gtk::prelude::*;

/// The facts, each with its name, in the order to show them.
pub fn read() -> Vec<(&'static str, String)> {
    let dmi = |name: &str| {
        fs::read_to_string(Path::new("/sys/class/dmi/id").join(name))
            .ok()
            .map(|text| text.trim().to_owned())
    };
    let (vendor, product, version) = (
        dmi("sys_vendor"),
        dmi("product_name"),
        dmi("product_version"),
    );
    let text = |path: &str| fs::read_to_string(path).ok();
    let os = text("/etc/os-release").or_else(|| text("/usr/lib/os-release"));
    let cards = graphics_cards();
    // Where the package was built to find it, else the usual places.
    let pci_ids = option_env!("HALFLING_PCI_IDS")
        .into_iter()
        .chain(PCI_IDS.iter().copied())
        .find_map(text);
    let graphics: Vec<String> = cards
        .iter()
        .filter_map(|(vendor, device, driver)| {
            graphics_name(pci_ids.as_deref(), vendor, device, driver.as_deref())
        })
        .fold(Vec::new(), |mut names, name| {
            if !names.contains(&name) {
                names.push(name);
            }
            names
        });
    let disk = gio::File::for_path("/")
        .query_filesystem_info("filesystem::size", gio::Cancellable::NONE)
        .ok()
        .map(|info| info.attribute_uint64("filesystem::size"))
        .filter(|bytes| *bytes > 0)
        .map(disk_size);
    let kernel = text("/proc/sys/kernel/osrelease").map(|text| text.trim().to_owned());
    let host = text("/proc/sys/kernel/hostname")
        .or_else(|| text("/etc/hostname"))
        .map(|text| text.trim().to_owned());

    let rows = [
        (
            "Model",
            model(vendor.as_deref(), product.as_deref(), version.as_deref()),
        ),
        (
            "Processor",
            text("/proc/cpuinfo").and_then(|t| processor(&t)),
        ),
        (
            "Memory",
            text("/proc/meminfo")
                .and_then(|t| memory_gb(&t))
                .map(|gb| format!("{gb} GB")),
        ),
        (
            "Graphics",
            Some(graphics.join(", ")).filter(|s| !s.is_empty()),
        ),
        ("Disk", disk),
        ("Operating system", os.and_then(|text| pretty_name(&text))),
        ("Kernel", kernel),
        ("Host name", host),
    ];
    rows.into_iter()
        .filter_map(|(name, value)| {
            value
                .filter(|value| !value.trim().is_empty())
                .map(|value| (name, value))
        })
        .collect()
}

/// Where the names of graphics chips may be kept.
const PCI_IDS: &[&str] = &[
    "/usr/share/hwdata/pci.ids",
    "/usr/share/misc/pci.ids",
    "/run/current-system/sw/share/hwdata/pci.ids",
];

/// What firmware puts in the fields it never filled in.
fn placeholder(text: &str) -> bool {
    let lower = text.to_lowercase();
    lower.is_empty()
        || [
            "to be filled",
            "default string",
            "system product name",
            "system manufacturer",
            "system version",
            "not specified",
            "not applicable",
            "o.e.m.",
            "unknown",
            "none",
        ]
        .iter()
        .any(|junk| lower.contains(junk))
}

/// Maker and model. Lenovo keeps the name people know in the version field.
pub fn model(vendor: Option<&str>, product: Option<&str>, version: Option<&str>) -> Option<String> {
    fn usable(text: Option<&str>) -> Option<&str> {
        text.map(str::trim).filter(|text| !placeholder(text))
    }
    let vendor = usable(vendor);
    let name = if vendor.is_some_and(|v| v.eq_ignore_ascii_case("lenovo")) {
        usable(version).or_else(|| usable(product))
    } else {
        usable(product)
    };
    match (vendor, name) {
        (Some(vendor), Some(name)) if name.to_lowercase().starts_with(&vendor.to_lowercase()) => {
            Some(name.to_owned())
        }
        (Some(vendor), Some(name)) => Some(format!("{vendor} {name}")),
        (None, Some(name)) => Some(name.to_owned()),
        (Some(vendor), None) => Some(vendor.to_owned()),
        (None, None) => None,
    }
}

/// The processor's name, with how many threads it runs.
pub fn processor(cpuinfo: &str) -> Option<String> {
    let field = |wanted: &str| {
        cpuinfo.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            (key.trim() == wanted && !value.trim().is_empty()).then(|| value.trim().to_owned())
        })
    };
    let name = field("model name")
        .or_else(|| field("Model"))
        .or_else(|| field("Hardware"))?;
    let name = name
        .replace("(R)", "")
        .replace("(TM)", "")
        .replace("(tm)", "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let threads = cpuinfo
        .lines()
        .filter(|line| {
            line.split(':')
                .next()
                .is_some_and(|key| key.trim() == "processor")
        })
        .count();
    Some(if threads > 1 {
        format!("{name} \u{d7} {threads}")
    } else {
        name
    })
}

/// Installed memory in whole gigabytes, as `MemTotal` says it (a little less
/// than what is in the machine, so it is rounded up).
pub fn memory_gb(meminfo: &str) -> Option<u64> {
    let kilobytes: u64 = meminfo
        .lines()
        .find_map(|line| line.strip_prefix("MemTotal:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    Some(kilobytes.div_ceil(1024 * 1024).max(1))
}

/// A disk's size as it is sold: decimal gigabytes, or terabytes from 1000.
pub fn disk_size(bytes: u64) -> String {
    let gb = (bytes as f64 / 1e9).round() as u64;
    if gb >= 1000 {
        let tb = bytes as f64 / 1e12;
        let text = format!("{tb:.1}");
        format!("{} TB", text.strip_suffix(".0").unwrap_or(&text))
    } else {
        format!("{} GB", gb.max(1))
    }
}

/// `PRETTY_NAME` of an os-release file.
pub fn pretty_name(os_release: &str) -> Option<String> {
    let value = os_release
        .lines()
        .find_map(|line| line.strip_prefix("PRETTY_NAME="))?
        .trim()
        .trim_matches(|c| c == '"' || c == '\'');
    (!value.is_empty()).then(|| value.to_owned())
}

/// Each graphics card's PCI vendor, device and driver.
#[allow(clippy::type_complexity)]
fn graphics_cards() -> Vec<(String, String, Option<String>)> {
    let Ok(entries) = fs::read_dir("/sys/class/drm") else {
        return Vec::new();
    };
    let mut names: Vec<_> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        // `card0`, not `card0-HDMI-A-1`.
        .filter(|name| {
            name.strip_prefix("card")
                .is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()))
        })
        .collect();
    names.sort();
    names
        .into_iter()
        .filter_map(|name| {
            let device = Path::new("/sys/class/drm").join(name).join("device");
            let id = |file: &str| {
                fs::read_to_string(device.join(file))
                    .ok()
                    .map(|text| text.trim().trim_start_matches("0x").to_lowercase())
            };
            let driver = fs::read_link(device.join("driver"))
                .ok()
                .and_then(|path| path.file_name().map(|n| n.to_string_lossy().into_owned()));
            Some((id("vendor")?, id("device")?, driver))
        })
        .collect()
}

/// What to call a card: the name in `pci.ids` if there is a file, else the
/// maker alone.
pub fn graphics_name(
    pci_ids: Option<&str>,
    vendor: &str,
    device: &str,
    driver: Option<&str>,
) -> Option<String> {
    if driver.is_some_and(|driver| ["simple-framebuffer", "simpledrm"].contains(&driver)) {
        return None;
    }
    let maker = match vendor {
        "8086" => Some("Intel"),
        "1002" => Some("AMD"),
        "10de" => Some("NVIDIA"),
        "1af4" | "1234" => Some("Virtual"),
        "15ad" => Some("VMware"),
        _ => None,
    };
    if let Some(found) = pci_ids.and_then(|ids| pci_name(ids, vendor, device)) {
        return Some(match maker {
            Some(maker) if !found.contains(maker) => format!("{maker} {found}"),
            _ => found,
        });
    }
    maker.map(|maker| format!("{maker} graphics"))
}

/// A device's name in a `pci.ids` file: the part in brackets if it has one, as
/// that is the name on the box.
pub fn pci_name(pci_ids: &str, vendor: &str, device: &str) -> Option<String> {
    let mut inside = false;
    for line in pci_ids.lines() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        if !line.starts_with('\t') {
            if inside {
                return None;
            }
            inside = line.split_whitespace().next() == Some(vendor);
        } else if inside && !line.starts_with("\t\t") {
            let rest = line.trim_start();
            let (id, name) = rest.split_once(char::is_whitespace)?;
            if id == device {
                let name = name.trim();
                let short = name
                    .rfind('[')
                    .and_then(|start| name[start + 1..].strip_suffix(']'))
                    .unwrap_or(name);
                return Some(short.to_owned());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_joins_maker_and_name() {
        assert_eq!(
            model(Some("Framework"), Some("Laptop 13"), None).as_deref(),
            Some("Framework Laptop 13")
        );
        assert_eq!(
            model(
                Some("LENOVO"),
                Some("20XW0055GE"),
                Some("ThinkPad X1 Carbon Gen 9")
            )
            .as_deref(),
            Some("LENOVO ThinkPad X1 Carbon Gen 9")
        );
        assert_eq!(
            model(Some("Dell Inc."), Some("Dell Inc. XPS"), None).as_deref(),
            Some("Dell Inc. XPS")
        );
    }

    #[test]
    fn model_skips_what_firmware_left_blank() {
        assert_eq!(
            model(Some("To Be Filled By O.E.M."), Some("Default string"), None),
            None
        );
        assert_eq!(
            model(Some("ASUS"), Some("System Product Name"), None).as_deref(),
            Some("ASUS")
        );
        assert_eq!(model(None, None, None), None);
    }

    #[test]
    fn processor_is_named_once_with_threads() {
        let info = "processor\t: 0\nmodel name\t: 12th Gen Intel(R) Core(TM) i7-1260P\n\n\
                    processor\t: 1\nmodel name\t: 12th Gen Intel(R) Core(TM) i7-1260P\n";
        assert_eq!(
            processor(info).as_deref(),
            Some("12th Gen Intel Core i7-1260P \u{d7} 2")
        );
        assert_eq!(
            processor("processor\t: 0\nmodel name\t: Some CPU\n").as_deref(),
            Some("Some CPU")
        );
        assert_eq!(processor("processor\t: 0\n"), None);
    }

    #[test]
    fn memory_rounds_up_to_whole_gigabytes() {
        assert_eq!(
            memory_gb("MemTotal:       16218924 kB\nMemFree: 1 kB\n"),
            Some(16)
        );
        assert_eq!(memory_gb("MemTotal:       32768000 kB\n"), Some(32));
        assert_eq!(memory_gb("MemTotal:        7900000 kB\n"), Some(8));
        assert_eq!(memory_gb("MemFree: 5 kB\n"), None);
    }

    #[test]
    fn disks_are_sized_as_sold() {
        assert_eq!(disk_size(512_110_190_592), "512 GB");
        assert_eq!(disk_size(1_000_204_886_016), "1 TB");
        assert_eq!(disk_size(2_000_398_934_016), "2 TB");
        assert_eq!(disk_size(1_500_000_000_000), "1.5 TB");
    }

    #[test]
    fn os_name_is_unquoted() {
        let text = "NAME=NixOS\nPRETTY_NAME=\"NixOS 25.11 (Xantusia)\"\nID=nixos\n";
        assert_eq!(pretty_name(text).as_deref(), Some("NixOS 25.11 (Xantusia)"));
        assert_eq!(pretty_name("NAME=x\n"), None);
    }

    const IDS: &str = "# comment\n\
        8086  Intel Corporation\n\
        \t46a6  Alder Lake-P GT2 [Iris Xe Graphics]\n\
        \t\t1028 0a5a  Some subsystem\n\
        \t46a8  Other\n\
        10de  NVIDIA Corporation\n\
        \t2684  AD102 [GeForce RTX 4090]\n";

    #[test]
    fn graphics_are_named_from_pci_ids() {
        assert_eq!(
            pci_name(IDS, "8086", "46a6").as_deref(),
            Some("Iris Xe Graphics")
        );
        assert_eq!(pci_name(IDS, "8086", "46a8").as_deref(), Some("Other"));
        assert_eq!(pci_name(IDS, "8086", "2684"), None);
        assert_eq!(
            graphics_name(Some(IDS), "10de", "2684", Some("nvidia")).as_deref(),
            Some("NVIDIA GeForce RTX 4090")
        );
        assert_eq!(
            graphics_name(Some(IDS), "8086", "46a6", None).as_deref(),
            Some("Intel Iris Xe Graphics")
        );
    }

    #[test]
    fn graphics_fall_back_to_the_maker() {
        assert_eq!(
            graphics_name(None, "1002", "73bf", Some("amdgpu")).as_deref(),
            Some("AMD graphics")
        );
        assert_eq!(graphics_name(None, "abcd", "1", None), None);
        assert_eq!(graphics_name(None, "1234", "1", Some("simpledrm")), None);
    }
}
