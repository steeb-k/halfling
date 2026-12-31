//! A NetworkManager connection as it goes over D-Bus, `a{sa{sv}}`: reading
//! what a page shows from one, changing it and making new ones.

use std::collections::BTreeMap;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr};

use glib::Variant;
use glib::variant::{DictEntry, ToVariant};

use crate::Secret;

pub(crate) const WIFI: &str = "802-11-wireless";
pub(crate) const SECURITY: &str = "802-11-wireless-security";
pub(crate) const EAP: &str = "802-1x";
pub(crate) const WIRED: &str = "802-3-ethernet";
pub(crate) const WIREGUARD: &str = "wireguard";

/// The sections of one connection. They may hold secrets, so printing one
/// names the sections alone.
#[derive(Clone, Default, PartialEq)]
pub struct Profile(pub(crate) BTreeMap<String, BTreeMap<String, Variant>>);

impl fmt::Debug for Profile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.0.keys()).finish()
    }
}

/// How a Wi-Fi network lets one in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Security {
    #[default]
    Open,
    /// Encrypted without a password (OWE).
    Enhanced,
    /// WPA or WPA2 with a password, and WPA3 where both are offered.
    Wpa,
    /// WPA3 alone.
    Wpa3,
    Enterprise,
    /// WEP and whatever else is not offered here.
    Unsupported,
}

impl Security {
    pub fn describe(self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::Enhanced => "Encrypted, no password",
            Self::Wpa => "WPA2",
            Self::Wpa3 => "WPA3",
            Self::Enterprise => "Enterprise",
            Self::Unsupported => "Not supported here",
        }
    }

    pub fn needs_password(self) -> bool {
        matches!(self, Self::Wpa | Self::Wpa3)
    }
}

/// The inner method of an enterprise network.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EapMethod {
    /// PEAP with MSCHAPv2.
    #[default]
    Peap,
    /// Tunneled TLS with PAP.
    Ttls,
}

/// What was typed to get onto a network.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Credentials {
    #[default]
    None,
    Password(Secret),
    Enterprise {
        method: EapMethod,
        identity: String,
        password: Secret,
        /// The name shown outside the tunnel; may be empty.
        anonymous: String,
        /// A certificate authority to check the network against.
        certificate: Option<String>,
    },
}

/// Why these cannot be right for such a network, before anything is sent.
pub fn check_credentials(security: Security, credentials: &Credentials) -> Result<(), String> {
    match (security, credentials) {
        (Security::Unsupported, _) => Err("This kind of network is not supported here yet".into()),
        (Security::Open | Security::Enhanced, _) => Ok(()),
        (Security::Wpa, Credentials::Password(password)) => {
            let text = password.expose();
            let hex = text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit());
            if hex || (8..=63).contains(&text.len()) {
                Ok(())
            } else {
                Err("A WPA password has 8 to 63 characters".into())
            }
        }
        (Security::Wpa3, Credentials::Password(password)) if !password.is_empty() => Ok(()),
        (Security::Wpa3, _) | (Security::Wpa, _) => Err("Enter the password".into()),
        (
            Security::Enterprise,
            Credentials::Enterprise {
                identity, password, ..
            },
        ) => {
            if identity.trim().is_empty() || password.is_empty() {
                Err("Enter the identity and the password".into())
            } else {
                Ok(())
            }
        }
        (Security::Enterprise, _) => Err("Enter the identity and the password".into()),
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Addressing {
    /// None at all: the family is not used.
    Disabled,
    Manual,
    /// From the network; what else is given is then extra.
    #[default]
    Automatic,
}

/// How an address family is set up.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ip {
    pub how: Addressing,
    /// `address/prefix`.
    pub addresses: Vec<String>,
    pub gateway: String,
    pub dns: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    V4,
    V6,
}

impl Family {
    fn section(self) -> &'static str {
        match self {
            Self::V4 => "ipv4",
            Self::V6 => "ipv6",
        }
    }

    fn holds(self, address: IpAddr) -> bool {
        match self {
            Self::V4 => address.is_ipv4(),
            Self::V6 => address.is_ipv6(),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::V4 => "IPv4",
            Self::V6 => "IPv6",
        }
    }
}

/// `address/prefix` of this family.
pub(crate) fn parse_address(family: Family, text: &str) -> Result<(IpAddr, u32), String> {
    let wrong = || {
        format!(
            "\"{text}\" is not an {} address with a prefix",
            family.name()
        )
    };
    let (address, prefix) = text.trim().split_once('/').ok_or_else(wrong)?;
    let address: IpAddr = address.parse().map_err(|_| wrong())?;
    let prefix: u32 = prefix.parse().map_err(|_| wrong())?;
    let longest = if family == Family::V4 { 32 } else { 128 };
    if !family.holds(address) || prefix > longest || prefix == 0 {
        return Err(wrong());
    }
    Ok((address, prefix))
}

fn parse_host(family: Family, text: &str) -> Result<IpAddr, String> {
    text.trim()
        .parse()
        .ok()
        .filter(|&address| family.holds(address))
        .ok_or_else(|| format!("\"{text}\" is not an {} address", family.name()))
}

/// Which hardware address a connection shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Mac {
    /// NetworkManager's configured default.
    #[default]
    Default,
    Permanent,
    Random,
    /// One made up for this network and kept.
    Stable,
    /// Anything else, set by hand.
    Other(String),
}

impl Mac {
    pub const CHOICES: [(Self, &str); 4] = [
        (Self::Default, "Default"),
        (Self::Permanent, "The hardware's own"),
        (Self::Stable, "Random, the same each time here"),
        (Self::Random, "Random each time"),
    ];

    fn text(&self) -> Option<&str> {
        match self {
            Self::Default => None,
            Self::Permanent => Some("permanent"),
            Self::Random => Some("random"),
            Self::Stable => Some("stable"),
            Self::Other(text) => Some(text),
        }
    }

    fn from_text(text: &str) -> Self {
        match text {
            "" => Self::Default,
            "permanent" => Self::Permanent,
            "random" => Self::Random,
            "stable" => Self::Stable,
            other => Self::Other(other.to_owned()),
        }
    }
}

/// Whether the network costs by the byte.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Metered {
    #[default]
    Guess,
    Yes,
    No,
}

/// Bytes for a path NetworkManager is to read, as it wants them.
fn file_scheme(path: &str) -> Vec<u8> {
    let mut bytes = format!("file://{path}").into_bytes();
    bytes.push(0);
    bytes
}

impl Profile {
    /// From an `a{sa{sv}}`; anything else is empty.
    pub(crate) fn from_variant(value: &Variant) -> Self {
        let mut sections = BTreeMap::new();
        if value.type_().as_str() == "a{sa{sv}}" {
            for section in value.iter() {
                let Some(name) = section.child_value(0).str().map(str::to_owned) else {
                    continue;
                };
                let values = section
                    .child_value(1)
                    .iter()
                    .filter_map(|entry| {
                        let key = entry.child_value(0).str()?.to_owned();
                        Some((key, entry.child_value(1).as_variant()?))
                    })
                    .collect();
                sections.insert(name, values);
            }
        }
        Self(sections)
    }

    pub(crate) fn to_variant(&self) -> Variant {
        let sections = self.0.iter().map(|(name, values)| {
            let values = values
                .iter()
                .map(|(key, value)| DictEntry::new(key.clone(), value.clone()).to_variant());
            let values = Variant::array_from_iter_with_type(
                glib::VariantTy::new("{sv}").expect("a type"),
                values,
            );
            Variant::from_dict_entry(&name.to_variant(), &values)
        });
        Variant::array_from_iter_with_type(
            glib::VariantTy::new("{sa{sv}}").expect("a type"),
            sections,
        )
    }

    pub(crate) fn get<T: glib::variant::FromVariant>(&self, section: &str, key: &str) -> Option<T> {
        self.0.get(section)?.get(key)?.get()
    }

    pub(crate) fn set(&mut self, section: &str, key: &str, value: impl ToVariant) {
        self.0
            .entry(section.to_owned())
            .or_default()
            .insert(key.to_owned(), value.to_variant());
    }

    /// For a value that is a variant already, which [`Self::set`] would box.
    pub(crate) fn set_variant(&mut self, section: &str, key: &str, value: Variant) {
        self.0
            .entry(section.to_owned())
            .or_default()
            .insert(key.to_owned(), value);
    }

    pub(crate) fn remove(&mut self, section: &str, key: &str) {
        if let Some(values) = self.0.get_mut(section) {
            values.remove(key);
        }
    }

    fn text(&self, section: &str, key: &str) -> String {
        self.get(section, key).unwrap_or_default()
    }

    pub fn id(&self) -> String {
        self.text("connection", "id")
    }

    /// NetworkManager's `connection.type`.
    pub fn kind(&self) -> String {
        self.text("connection", "type")
    }

    pub fn ssid(&self) -> Option<Vec<u8>> {
        self.get(WIFI, "ssid")
    }

    pub fn security(&self) -> Security {
        match self.text(SECURITY, "key-mgmt").as_str() {
            "" if !self.0.contains_key(SECURITY) => Security::Open,
            "owe" => Security::Enhanced,
            "wpa-psk" => Security::Wpa,
            "sae" => Security::Wpa3,
            "wpa-eap" | "wpa-eap-suite-b-192" => Security::Enterprise,
            _ => Security::Unsupported,
        }
    }

    /// Renames the connection, or says why not.
    pub fn set_id(&mut self, id: &str) -> Result<(), String> {
        let id = id.trim();
        if id.is_empty() || id.chars().any(char::is_control) {
            return Err("Enter a name".into());
        }
        self.set("connection", "id", id);
        Ok(())
    }

    /// Takes out every secret, should a daemon ever have handed one over.
    /// NetworkManager keeps what a change leaves unsaid, so a change never has
    /// to carry a key.
    pub(crate) fn strip_secrets(&mut self) {
        for (section, keys) in [
            (WIREGUARD, &["private-key"][..]),
            (
                SECURITY,
                &[
                    "psk",
                    "leap-password",
                    "wep-key0",
                    "wep-key1",
                    "wep-key2",
                    "wep-key3",
                ],
            ),
            (EAP, &["password", "password-raw", "private-key-password"]),
            ("vpn", &["secrets"]),
        ] {
            for key in keys {
                self.remove(section, key);
            }
        }
        let peers = self.0.get_mut(WIREGUARD).and_then(|s| s.get_mut("peers"));
        if let Some(peers) = peers
            && peers.type_().as_str() == "aa{sv}"
            && peers
                .iter()
                .any(|peer| glib::VariantDict::new(Some(&peer)).contains("preshared-key"))
        {
            let without = peers.iter().map(|peer| {
                let peer = glib::VariantDict::new(Some(&peer));
                peer.remove("preshared-key");
                peer.end()
            });
            *peers = Variant::array_from_iter_with_type(glib::VariantTy::VARDICT, without);
        }
    }

    pub fn autoconnect(&self) -> bool {
        self.get("connection", "autoconnect").unwrap_or(true)
    }

    pub fn set_autoconnect(&mut self, on: bool) {
        self.set("connection", "autoconnect", on);
    }

    pub fn metered(&self) -> Metered {
        match self.get::<i32>("connection", "metered") {
            Some(1) => Metered::Yes,
            Some(2) => Metered::No,
            _ => Metered::Guess,
        }
    }

    pub fn set_metered(&mut self, metered: Metered) {
        let value: i32 = match metered {
            Metered::Guess => 0,
            Metered::Yes => 1,
            Metered::No => 2,
        };
        self.set("connection", "metered", value);
    }

    fn link_section(&self) -> &'static str {
        if self.kind() == WIRED { WIRED } else { WIFI }
    }

    pub fn mac(&self) -> Mac {
        let section = self.link_section();
        let named: Option<String> = self.get(section, "assigned-mac-address");
        match named {
            Some(text) => Mac::from_text(&text),
            None => match self.get::<Vec<u8>>(section, "cloned-mac-address") {
                Some(bytes) if !bytes.is_empty() => Mac::Other(
                    bytes
                        .iter()
                        .map(|b| format!("{b:02X}"))
                        .collect::<Vec<_>>()
                        .join(":"),
                ),
                _ => Mac::Default,
            },
        }
    }

    pub fn set_mac(&mut self, mac: &Mac) {
        let section = self.link_section();
        self.remove(section, "cloned-mac-address");
        match mac.text() {
            Some(text) => self.set(section, "assigned-mac-address", text),
            None => self.remove(section, "assigned-mac-address"),
        }
    }

    pub fn ip(&self, family: Family) -> Ip {
        let section = family.section();
        let method = self.text(section, "method");
        let addresses = self
            .0
            .get(section)
            .and_then(|values| values.get("address-data"))
            .map(|data| {
                data.iter()
                    .filter_map(|one| {
                        let one = glib::VariantDict::new(Some(&one));
                        let address = one.lookup_value("address", None)?;
                        let prefix = one.lookup_value("prefix", None)?.get::<u32>()?;
                        Some(format!("{}/{prefix}", address.str()?))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let dns = match self.get::<Vec<String>>(section, "dns-data") {
            Some(dns) => dns,
            None => match family {
                // In network byte order.
                Family::V4 => self
                    .get::<Vec<u32>>(section, "dns")
                    .unwrap_or_default()
                    .into_iter()
                    .map(|n| Ipv4Addr::from(n.to_ne_bytes()).to_string())
                    .collect(),
                Family::V6 => self
                    .get::<Vec<Vec<u8>>>(section, "dns")
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|bytes| <[u8; 16]>::try_from(bytes).ok())
                    .map(|bytes| std::net::Ipv6Addr::from(bytes).to_string())
                    .collect(),
            },
        };
        Ip {
            how: match method.as_str() {
                "manual" => Addressing::Manual,
                // The old word, for IPv6.
                "disabled" | "ignore" => Addressing::Disabled,
                _ => Addressing::Automatic,
            },
            addresses,
            gateway: self.text(section, "gateway"),
            dns,
        }
    }

    /// Writes the family's settings, or says what is wrong with them and
    /// changes nothing.
    pub fn set_ip(&mut self, family: Family, ip: &Ip) -> Result<(), String> {
        let section = family.section();
        if ip.how == Addressing::Disabled {
            // NetworkManager refuses addresses, servers and `link-local` along
            // with it, and would still set up the routes and rules.
            for key in [
                "addresses",
                "address-data",
                "gateway",
                "routes",
                "route-data",
                "routing-rules",
                "link-local",
                "dns",
                "dns-data",
                "dns-search",
                "ignore-auto-dns",
            ] {
                self.remove(section, key);
            }
            self.set(section, "method", "disabled");
            return Ok(());
        }
        let mut addresses = Vec::new();
        for text in ip.addresses.iter().filter(|a| !a.trim().is_empty()) {
            let (address, prefix) = parse_address(family, text)?;
            let entry = glib::VariantDict::new(None);
            entry.insert("address", address.to_string());
            entry.insert("prefix", prefix);
            addresses.push(entry.end());
        }
        let gateway = ip.gateway.trim();
        if !gateway.is_empty() {
            parse_host(family, gateway)?;
        }
        let mut dns = Vec::new();
        for text in ip.dns.iter().filter(|a| !a.trim().is_empty()) {
            dns.push(parse_host(family, text)?.to_string());
        }
        if ip.how == Addressing::Manual && addresses.is_empty() {
            return Err(format!("Manual {} needs an address", family.name()));
        }
        // The old forms would stand beside the new ones.
        for old in ["addresses", "dns", "routes"] {
            self.remove(section, old);
        }
        let none = addresses.is_empty();
        self.set(
            section,
            "method",
            if ip.how == Addressing::Automatic {
                "auto"
            } else {
                "manual"
            },
        );
        self.set_variant(
            section,
            "address-data",
            Variant::array_from_iter_with_type(glib::VariantTy::VARDICT, addresses),
        );
        if gateway.is_empty() || none {
            self.remove(section, "gateway");
        } else {
            self.set(section, "gateway", gateway);
        }
        // With addresses of one's own, the network's servers are not wanted.
        self.set(section, "ignore-auto-dns", !dns.is_empty());
        self.set(section, "dns-data", dns);
        Ok(())
    }

    /// The sections that say how to get onto a Wi-Fi network. NetworkManager
    /// fills in the rest from the access point it is given with them.
    pub(crate) fn wifi(security: Security, credentials: &Credentials) -> Self {
        let mut profile = Self::default();
        let password = match credentials {
            Credentials::Password(password) => password.expose(),
            _ => "",
        };
        match security {
            Security::Open | Security::Unsupported => {}
            Security::Enhanced => profile.set(SECURITY, "key-mgmt", "owe"),
            Security::Wpa => {
                profile.set(SECURITY, "key-mgmt", "wpa-psk");
                profile.set(SECURITY, "psk", password);
            }
            Security::Wpa3 => {
                profile.set(SECURITY, "key-mgmt", "sae");
                profile.set(SECURITY, "psk", password);
            }
            Security::Enterprise => {
                profile.set(SECURITY, "key-mgmt", "wpa-eap");
                if let Credentials::Enterprise {
                    method,
                    identity,
                    password,
                    anonymous,
                    certificate,
                } = credentials
                {
                    let (outer, inner) = match method {
                        EapMethod::Peap => ("peap", "mschapv2"),
                        EapMethod::Ttls => ("ttls", "pap"),
                    };
                    profile.set(EAP, "eap", vec![outer.to_owned()]);
                    profile.set(EAP, "phase2-auth", inner);
                    profile.set(EAP, "identity", identity.trim());
                    profile.set(EAP, "password", password.expose());
                    if !anonymous.trim().is_empty() {
                        profile.set(EAP, "anonymous-identity", anonymous.trim());
                    }
                    if let Some(path) = certificate {
                        profile.set(EAP, "ca-cert", file_scheme(path));
                        // For a connection of one user's own, NetworkManager
                        // reads the file as that user and hands it on. It is
                        // otherwise for wpa_supplicant to open, which cannot
                        // look into a home directory.
                        let user = glib::user_name();
                        profile.set(
                            "connection",
                            "permissions",
                            vec![format!("user:{}:", user.to_string_lossy())],
                        );
                    }
                }
            }
        }
        profile
    }

    /// A network that does not announce itself.
    pub(crate) fn hidden(ssid: &str, security: Security, credentials: &Credentials) -> Self {
        let mut profile = Self::wifi(security, credentials);
        profile.set("connection", "id", ssid);
        profile.set("connection", "type", WIFI);
        profile.set(WIFI, "ssid", ssid.as_bytes().to_vec());
        profile.set(WIFI, "hidden", true);
        profile
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn password(text: &str) -> Credentials {
        Credentials::Password(Secret::new(text))
    }

    fn enterprise() -> Credentials {
        Credentials::Enterprise {
            method: EapMethod::Ttls,
            identity: " me ".into(),
            password: Secret::new("hunter2hunter2"),
            anonymous: String::new(),
            certificate: Some("/x/ca.pem".into()),
        }
    }

    #[test]
    fn nothing_that_holds_a_secret_prints_it() {
        for credentials in [password("correct horse"), enterprise()] {
            let profile = Profile::wifi(Security::Enterprise, &credentials);
            let hidden = Profile::hidden("x", Security::Wpa, &credentials);
            let printed = format!(
                "{credentials:?} {profile:?} {hidden:#?} {:?}",
                Secret::new("correct horse")
            );
            assert!(!printed.contains("correct horse"), "{printed}");
            assert!(!printed.contains("hunter2"), "{printed}");
        }
    }

    #[test]
    fn a_new_network_of_each_kind() {
        let open = Profile::wifi(Security::Open, &Credentials::None);
        assert_eq!(open.security(), Security::Open);
        for security in [Security::Wpa, Security::Wpa3, Security::Enhanced] {
            assert_eq!(
                Profile::wifi(security, &password("12345678")).security(),
                security
            );
        }
        let eap = Profile::wifi(Security::Enterprise, &enterprise());
        assert_eq!(eap.security(), Security::Enterprise);
        assert_eq!(eap.text(EAP, "identity"), "me");
        assert_eq!(eap.text(EAP, "phase2-auth"), "pap");
        assert_eq!(
            eap.get::<Vec<u8>>(EAP, "ca-cert"),
            Some(b"file:///x/ca.pem\0".to_vec())
        );
        let owner: Vec<String> = eap.get("connection", "permissions").unwrap();
        assert!(owner[0].starts_with("user:"));
        assert!(
            !Profile::wifi(Security::Wpa, &password("12345678"))
                .0
                .contains_key("connection")
        );
        let hidden = Profile::hidden("caf\u{e9}", Security::Open, &Credentials::None);
        assert_eq!(hidden.ssid(), Some("caf\u{e9}".as_bytes().to_vec()));
        assert_eq!(hidden.get(WIFI, "hidden"), Some(true));
        // What goes out comes back.
        assert_eq!(Profile::from_variant(&eap.to_variant()), eap);
        assert_eq!(eap.to_variant().type_().as_str(), "a{sa{sv}}");
    }

    #[test]
    fn passwords_that_cannot_work_are_refused_before_sending() {
        assert!(check_credentials(Security::Wpa, &password("short")).is_err());
        assert!(check_credentials(Security::Wpa, &password(&"a".repeat(64))).is_ok());
        assert!(check_credentials(Security::Wpa, &password(&"g".repeat(64))).is_err());
        assert!(check_credentials(Security::Wpa3, &password("x")).is_ok());
        assert!(check_credentials(Security::Wpa3, &password("")).is_err());
        assert!(check_credentials(Security::Enterprise, &password("12345678")).is_err());
        assert!(check_credentials(Security::Enterprise, &enterprise()).is_ok());
        assert!(check_credentials(Security::Unsupported, &Credentials::None).is_err());
    }

    #[test]
    fn manual_addresses_are_checked_and_replace_the_old_forms() {
        let mut profile = Profile::default();
        profile.set("ipv4", "method", "auto");
        profile.set("ipv4", "dns", vec![u32::from_ne_bytes([9, 9, 9, 9])]);
        assert_eq!(profile.ip(Family::V4).dns, ["9.9.9.9"]);
        let before = profile.clone();
        let mut ip = Ip {
            how: Addressing::Manual,
            addresses: vec!["10.0.0.2/24".into()],
            gateway: "10.0.0.1".into(),
            dns: vec!["1.1.1.1".into()],
        };
        for wrong in ["10.0.0.2", "10.0.0.2/33", "fe80::1/64", "x/8"] {
            let mut bad = ip.clone();
            bad.addresses = vec![wrong.into()];
            assert!(profile.set_ip(Family::V4, &bad).is_err(), "{wrong}");
        }
        let mut none = ip.clone();
        none.addresses.clear();
        assert!(profile.set_ip(Family::V4, &none).is_err());
        assert_eq!(profile, before);
        profile.set_ip(Family::V4, &ip).unwrap();
        assert_eq!(profile.ip(Family::V4), ip);
        assert_eq!(profile.get::<Vec<u32>>("ipv4", "dns"), None);
        ip.how = Addressing::Automatic;
        ip.addresses.clear();
        ip.gateway.clear();
        ip.dns.clear();
        profile.set_ip(Family::V4, &ip).unwrap();
        assert_eq!(profile.ip(Family::V4), ip);
        assert_eq!(profile.get("ipv4", "ignore-auto-dns"), Some(false));
    }

    #[test]
    fn a_disabled_family_keeps_nothing_networkmanager_would_refuse() {
        for family in [Family::V4, Family::V6] {
            let section = family.section();
            let mut profile = Profile::default();
            profile.set(section, "method", "manual");
            profile.set(section, "gateway", "10.0.0.1");
            profile.set(section, "dns-search", vec!["home".to_owned()]);
            profile.set(section, "dns-data", vec!["9.9.9.9".to_owned()]);
            profile.set(section, "link-local", 3);
            for key in ["routes", "route-data", "routing-rules"] {
                profile.set(section, key, vec!["one".to_owned()]);
            }
            let other = match family {
                Family::V4 => Family::V6.section(),
                Family::V6 => Family::V4.section(),
            };
            profile.set(other, "route-data", vec!["one".to_owned()]);
            let untouched = profile.0[other].clone();
            // What the rows still say does not count.
            let mut ip = Ip {
                how: Addressing::Disabled,
                addresses: vec!["not an address".into()],
                ..Ip::default()
            };
            profile.set_ip(family, &ip).unwrap();
            assert_eq!(profile.text(section, "method"), "disabled");
            assert_eq!(profile.0[section].len(), 1);
            assert_eq!(profile.0[other], untouched);
            ip.addresses.clear();
            assert_eq!(profile.ip(family), ip);
            profile.set(section, "method", "ignore");
            assert_eq!(profile.ip(family).how, Addressing::Disabled);
        }
    }

    #[test]
    fn the_small_choices_round_trip() {
        let mut profile = Profile::default();
        profile.set("connection", "type", WIRED);
        assert!(profile.autoconnect());
        profile.set_autoconnect(false);
        assert!(!profile.autoconnect());
        for metered in [Metered::Yes, Metered::No, Metered::Guess] {
            profile.set_metered(metered);
            assert_eq!(profile.metered(), metered);
        }
        for (mac, _) in Mac::CHOICES {
            profile.set_mac(&mac);
            assert_eq!(profile.mac(), mac);
        }
        assert!(!profile.0.contains_key(WIFI));
    }
}
