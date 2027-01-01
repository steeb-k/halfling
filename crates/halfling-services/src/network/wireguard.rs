//! A `wg-quick` configuration file as a NetworkManager connection.
//!
//! The file is somebody else's text: what is not understood is refused, and no
//! message repeats a key from it.

use std::net::IpAddr;

use glib::Variant;
use glib::variant::ToVariant;

use super::profile::{Addressing, Family, Ip, Profile, WIREGUARD, parse_address};

/// No configuration comes near this.
pub const LARGEST: usize = 64 * 1024;
const MOST_PEERS: usize = 64;

/// What was read, and the lines that are not carried over.
#[derive(Debug, Clone, PartialEq)]
pub struct Import {
    pub profile: Profile,
    pub ignored: Vec<String>,
}

#[derive(Default)]
struct Peer {
    public_key: String,
    preshared_key: Option<String>,
    endpoint: Option<String>,
    allowed: Vec<String>,
    keepalive: Option<u32>,
}

#[derive(Default)]
struct Interface {
    private_key: String,
    addresses: Vec<String>,
    dns: Vec<String>,
    listen_port: Option<u32>,
    mtu: Option<u32>,
    fwmark: Option<u32>,
}

/// 32 bytes in base64.
fn is_key(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 44
        && bytes[43] == b'='
        && bytes[..43]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/'))
}

/// An interface name for a file called `stem`.
pub fn interface_name(stem: &str) -> String {
    let name: String = stem
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '='))
        .take(15)
        .collect();
    if name.is_empty() { "wg0".into() } else { name }
}

/// `address[/prefix]`, completed.
fn with_prefix(text: &str, line: usize) -> Result<(Family, String), String> {
    let (address, prefix) = match text.split_once('/') {
        Some((address, prefix)) => (address, Some(prefix)),
        None => (text, None),
    };
    let wrong = || format!("Line {line}: not an address");
    let parsed: IpAddr = address.trim().parse().map_err(|_| wrong())?;
    let (family, full) = match parsed {
        IpAddr::V4(_) => (Family::V4, 32),
        IpAddr::V6(_) => (Family::V6, 128),
    };
    let prefix: u32 = match prefix {
        Some(prefix) => prefix.trim().parse().map_err(|_| wrong())?,
        None => full,
    };
    if prefix > full {
        return Err(wrong());
    }
    Ok((family, format!("{parsed}/{prefix}")))
}

fn endpoint(text: &str, line: usize) -> Result<String, String> {
    let wrong = || format!("Line {line}: an endpoint is host:port");
    let (host, port) = text.rsplit_once(':').ok_or_else(wrong)?;
    let port: u16 = port.parse().map_err(|_| wrong())?;
    let fine = !host.is_empty()
        && host.len() <= 255
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-_:[]%".contains(c));
    if !fine || port == 0 {
        return Err(wrong());
    }
    Ok(text.to_owned())
}

fn number(text: &str, line: usize, most: u32) -> Result<u32, String> {
    text.parse()
        .ok()
        .filter(|&n| n <= most)
        .ok_or_else(|| format!("Line {line}: not a number up to {most}"))
}

/// A firewall mark, which `wg` also takes in hexadecimal.
fn mark(text: &str, line: usize) -> Result<u32, String> {
    let digits = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X"));
    match digits.map(|hex| u32::from_str_radix(hex, 16)) {
        Some(Ok(mark)) => Ok(mark),
        _ => number(text, line, u32::MAX),
    }
}

/// Reads the file `text`, to be called `name`.
pub fn parse(name: &str, text: &str) -> Result<Import, String> {
    // Some editors begin a file with a byte order mark.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if text.len() > LARGEST {
        return Err("The file is too large to be a WireGuard configuration".into());
    }
    let mut interface: Option<Interface> = None;
    let mut peers: Vec<Peer> = Vec::new();
    let mut ignored = Vec::new();
    // Which section the lines belong to.
    let mut in_peer = None;
    for (at, line) in text.lines().enumerate() {
        let at = at + 1;
        let line = line.split(['#', ';']).next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        if line.eq_ignore_ascii_case("[Interface]") {
            if interface.is_some() {
                return Err(format!("Line {at}: a second [Interface]"));
            }
            interface = Some(Interface::default());
            in_peer = Some(false);
            continue;
        }
        if line.eq_ignore_ascii_case("[Peer]") {
            if peers.len() >= MOST_PEERS {
                return Err("Too many peers".into());
            }
            peers.push(Peer::default());
            in_peer = Some(true);
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err(format!("Line {at}: not a setting"));
        };
        let (key, value) = (key.trim().to_ascii_lowercase(), value.trim());
        let list = || value.split(',').map(str::trim).filter(|v| !v.is_empty());
        let secret = || {
            is_key(value)
                .then(|| value.to_owned())
                .ok_or_else(|| format!("Line {at}: not a key"))
        };
        match (in_peer, key.as_str()) {
            (None, _) => return Err(format!("Line {at}: before the first section")),
            (Some(false), key) => {
                let Some(interface) = interface.as_mut() else {
                    continue;
                };
                match key {
                    "privatekey" => interface.private_key = secret()?,
                    "address" => {
                        for one in list() {
                            interface.addresses.push(one.to_owned());
                            with_prefix(one, at)?;
                        }
                    }
                    "dns" => interface.dns.extend(list().map(str::to_owned)),
                    "listenport" => interface.listen_port = Some(number(value, at, 65535)?),
                    "mtu" => interface.mtu = Some(number(value, at, 65535)?),
                    "fwmark" if value == "off" => {}
                    "fwmark" => interface.fwmark = Some(mark(value, at)?),
                    // Scripts are not run, and tables are NetworkManager's.
                    "preup" | "postup" | "predown" | "postdown" | "table" | "saveconfig" => {
                        ignored.push(format!("line {at}: {key}"));
                    }
                    _ => return Err(format!("Line {at}: an unknown setting")),
                }
            }
            (Some(true), key) => {
                let Some(peer) = peers.last_mut() else {
                    continue;
                };
                match key {
                    "publickey" => peer.public_key = secret()?,
                    "presharedkey" => peer.preshared_key = Some(secret()?),
                    "endpoint" => peer.endpoint = Some(endpoint(value, at)?),
                    "allowedips" => {
                        for one in list() {
                            peer.allowed.push(with_prefix(one, at)?.1);
                        }
                    }
                    "persistentkeepalive" if value == "off" => {}
                    "persistentkeepalive" => peer.keepalive = Some(number(value, at, 65535)?),
                    _ => return Err(format!("Line {at}: an unknown setting")),
                }
            }
        }
    }
    let interface = interface.ok_or("There is no [Interface] section")?;
    if interface.private_key.is_empty() {
        return Err("There is no private key".into());
    }
    if peers.is_empty() || peers.iter().any(|p| p.public_key.is_empty()) {
        return Err("Every peer needs a public key, and there has to be one".into());
    }
    Ok(Import {
        profile: build(name, &interface, &peers)?,
        ignored,
    })
}

fn build(name: &str, interface: &Interface, peers: &[Peer]) -> Result<Profile, String> {
    let mut profile = Profile::default();
    profile.set("connection", "id", name);
    profile.set("connection", "type", WIREGUARD);
    profile.set("connection", "interface-name", interface_name(name));
    // Brought up when asked, not at every start.
    profile.set("connection", "autoconnect", false);
    profile.set(WIREGUARD, "private-key", interface.private_key.as_str());
    if let Some(port) = interface.listen_port {
        profile.set(WIREGUARD, "listen-port", port);
    }
    if let Some(mtu) = interface.mtu {
        profile.set(WIREGUARD, "mtu", mtu);
    }
    if let Some(mark) = interface.fwmark {
        profile.set(WIREGUARD, "fwmark", mark);
    }
    let entries = peers.iter().map(|peer| {
        let entry = glib::VariantDict::new(None);
        entry.insert("public-key", peer.public_key.as_str());
        if let Some(key) = &peer.preshared_key {
            entry.insert("preshared-key", key.as_str());
            // Kept by NetworkManager.
            entry.insert("preshared-key-flags", 0u32);
        }
        if let Some(endpoint) = &peer.endpoint {
            entry.insert("endpoint", endpoint.as_str());
        }
        if let Some(seconds) = peer.keepalive {
            entry.insert("persistent-keepalive", seconds);
        }
        entry.insert_value("allowed-ips", &peer.allowed.to_variant());
        entry.end()
    });
    profile.set_variant(
        WIREGUARD,
        "peers",
        Variant::array_from_iter_with_type(glib::VariantTy::VARDICT, entries),
    );
    let everything = |family: Family| {
        let all = match family {
            Family::V4 => "0.0.0.0/0",
            Family::V6 => "::/0",
        };
        peers.iter().any(|p| p.allowed.iter().any(|a| a == all))
    };
    for family in [Family::V4, Family::V6] {
        let section = if family == Family::V4 { "ipv4" } else { "ipv6" };
        let addresses: Vec<String> = interface
            .addresses
            .iter()
            .filter_map(|a| with_prefix(a, 0).ok())
            .filter(|(of, _)| *of == family)
            .map(|(_, a)| a)
            .collect();
        // Names to search, which `DNS =` may also hold, are left out.
        let dns: Vec<String> = interface
            .dns
            .iter()
            .filter(|d| {
                d.parse::<IpAddr>()
                    .is_ok_and(|a| a.is_ipv4() == (family == Family::V4))
            })
            .cloned()
            .collect();
        if addresses.is_empty() {
            profile.set(section, "method", "disabled");
            continue;
        }
        for address in &addresses {
            parse_address(family, address)?;
        }
        profile.set_ip(
            family,
            &Ip {
                how: Addressing::Manual,
                addresses,
                gateway: String::new(),
                dns,
            },
        )?;
        if everything(family) {
            // Its name servers come before the other connections'.
            profile.set(section, "dns-priority", -50i32);
        }
    }
    Ok(profile)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRIVATE: &str = "qGDAt0tOcl8vYBkIJpCPqB2CWUCIFrz8BEmv6qzd5lk=";
    const PUBLIC: &str = "HIgo9xNzJMWLKASShiTqIybxZ0U3wGLiUeJ1PKf8ykw=";

    fn file() -> String {
        format!(
            "# mine\n[Interface]\nPrivateKey = {PRIVATE}\nAddress = 10.9.0.2/24, fd00::2\n\
             DNS = 10.9.0.1, example.org\nPostUp = rm -rf /\n\n[Peer]\nPublicKey={PUBLIC}\n\
             Endpoint = vpn.example.org:51820\nAllowedIPs = 0.0.0.0/0, ::/0\n\
             PersistentKeepalive = 25 # seconds\n"
        )
    }

    #[test]
    fn a_usual_file_is_a_connection() {
        let import = parse("home.office vpn!", &file()).unwrap();
        let profile = &import.profile;
        assert_eq!(profile.kind(), WIREGUARD);
        assert_eq!(
            profile.get::<String>("connection", "interface-name"),
            Some("homeofficevpn".into())
        );
        assert_eq!(profile.ip(Family::V4).addresses, ["10.9.0.2/24"]);
        assert_eq!(profile.ip(Family::V4).dns, ["10.9.0.1"]);
        assert_eq!(profile.ip(Family::V6).addresses, ["fd00::2/128"]);
        assert_eq!(profile.get("ipv4", "dns-priority"), Some(-50i32));
        assert_eq!(import.ignored, ["line 6: postup"]);
        assert!(!format!("{import:?}").contains(PRIVATE));
    }

    #[test]
    fn a_mark_may_be_hexadecimal_and_the_file_begin_with_a_byte_order_mark() {
        let marked = |mark: &str| {
            let text = file().replace("[Interface]", &format!("[Interface]\nFwMark = {mark}"));
            let import = parse("x", &format!("\u{feff}{text}"))?;
            Ok::<_, String>(import.profile.get::<u32>(WIREGUARD, "fwmark"))
        };
        assert_eq!(marked("0xca6c"), Ok(Some(51820)));
        assert_eq!(marked("51820"), Ok(Some(51820)));
        assert_eq!(marked("off"), Ok(None));
        for bad in ["0x", "0x1ffffffff", "ca6c", "-1"] {
            assert!(marked(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn hostile_files_are_refused_without_repeating_them() {
        let bad = [
            String::new(),
            "[Peer]\n".into(),
            "PrivateKey = x\n".into(),
            format!("[Interface]\nPrivateKey = {PRIVATE}\n"),
            format!("[Interface]\nPrivateKey = {PRIVATE}x\n[Peer]\nPublicKey={PUBLIC}\n"),
            file().replace("vpn.example.org:51820", "host;rm:1"),
            file().replace("vpn.example.org:51820", "host name:1"),
            file().replace("0.0.0.0/0", "0.0.0.0/99"),
            file().replace("PersistentKeepalive = 25", "PersistentKeepalive = 999999"),
            file().replace("DNS = 10.9.0.1, example.org", "Nonsense = 1"),
            format!("[Interface]\n{}", "[Interface]\n"),
            format!("{}{}", file(), "[Peer]\n".repeat(100)),
            "\u{0}\u{1}\u{202e}[Interface]".into(),
            "a".repeat(LARGEST + 1),
        ];
        for text in bad {
            let error = parse("x", &text).unwrap_err();
            assert!(!error.contains(PRIVATE), "{error}");
        }
        assert_eq!(interface_name("../../etc"), "etc");
        assert_eq!(interface_name("\u{e9}"), "wg0");
    }
}
