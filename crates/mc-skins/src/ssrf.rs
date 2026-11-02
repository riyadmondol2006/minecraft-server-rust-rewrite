//! SSRF guard: which addresses and URLs the web provider may fetch.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;

use reqwest::Url;

use crate::error::SkinError;

/// `true` for every address a public skin host must never resolve to:
/// loopback, private, link-local, CGNAT, multicast, unspecified, broadcast,
/// documentation/benchmark/reserved ranges, and IPv6 forms that embed such IPv4 addresses
/// (IPv4-mapped, IPv4-compatible, NAT64, 6to4, Teredo).
pub fn is_forbidden_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => forbidden_v4(v4),
        IpAddr::V6(v6) => forbidden_v6(v6),
    }
}

fn forbidden_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_broadcast()
        || a == 0                                   // 0.0.0.0/8 "this network"
        || (a == 100 && (64..=127).contains(&b))    // 100.64.0.0/10 CGNAT
        || (a == 192 && b == 0 && c == 0)           // 192.0.0.0/24 IETF protocol assignments
        || (a == 192 && b == 0 && c == 2)           // 192.0.2.0/24 TEST-NET-1
        || (a == 198 && (b == 18 || b == 19))       // 198.18.0.0/15 benchmarking
        || (a == 198 && b == 51 && c == 100)        // TEST-NET-2
        || (a == 203 && b == 0 && c == 113)         // TEST-NET-3
        || a >= 240 // 240.0.0.0/4 reserved (incl. broadcast)
}

fn forbidden_v6(ip: Ipv6Addr) -> bool {
    if ip.is_unspecified() || ip.is_loopback() || ip.is_multicast() {
        return true;
    }
    let s = ip.segments();
    // IPv4-mapped (::ffff:a.b.c.d) and IPv4-compatible (::a.b.c.d) addresses.
    if let Some(v4) = ip.to_ipv4_mapped() {
        return forbidden_v4(v4);
    }
    if s[..6] == [0, 0, 0, 0, 0, 0] {
        return true; // ::/96 incl. IPv4-compatible and ::1-like values
    }
    let embedded = |hi: u16, lo: u16| Ipv4Addr::new((hi >> 8) as u8, hi as u8, (lo >> 8) as u8, lo as u8);
    // NAT64 64:ff9b::/96 and local-use 64:ff9b:1::/48.
    if s[0] == 0x64 && s[1] == 0xff9b {
        return s[2..6] != [0, 0, 0, 0] || forbidden_v4(embedded(s[6], s[7]));
    }
    // 6to4 2002::/16 embeds the IPv4 address in bits 16..48.
    if s[0] == 0x2002 {
        return forbidden_v4(embedded(s[1], s[2]));
    }
    // Teredo 2001::/32.
    if s[0] == 0x2001 && s[1] == 0 {
        return true;
    }
    (s[0] & 0xfe00) == 0xfc00      // fc00::/7 unique local
        || (s[0] & 0xffc0) == 0xfe80   // fe80::/10 link-local
        || (s[0] & 0xffc0) == 0xfec0   // fec0::/10 deprecated site-local
        || (s[0] == 0x2001 && s[1] == 0x0db8) // documentation
        || (s[0] == 0x0100 && s[1..4] == [0, 0, 0]) // 100::/64 discard-only
}

/// Host names that always mean "this machine / internal network".
fn forbidden_name(host: &str) -> bool {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    h == "localhost"
        || h.ends_with(".localhost")
        || h.ends_with(".local")
        || h.ends_with(".internal")
        || h.ends_with(".localdomain")
        || h.ends_with(".home.arpa")
}

/// Static URL checks that need no DNS: http(s) only, a host, no credentials, and no
/// forbidden literal address/name. Used for the first request and for every redirect hop.
pub fn check_url(url: &Url) -> Result<(), SkinError> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(SkinError::InvalidArgument("only http(s) urls are allowed".into()));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(SkinError::InvalidArgument("urls with credentials are not allowed".into()));
    }
    match url.host() {
        None => Err(SkinError::InvalidArgument("only http(s) urls are allowed".into())),
        Some(url::Host::Ipv4(ip)) if is_forbidden_ip(IpAddr::V4(ip)) => Err(forbidden_host(&ip.to_string())),
        Some(url::Host::Ipv6(ip)) if is_forbidden_ip(IpAddr::V6(ip)) => Err(forbidden_host(&ip.to_string())),
        Some(url::Host::Domain(d)) if forbidden_name(d) => Err(forbidden_host(d)),
        Some(_) => Ok(()),
    }
}

fn forbidden_host(host: &str) -> SkinError {
    SkinError::InvalidArgument(format!("host '{host}' resolves to a private or reserved address"))
}

/// `*.example.com` / `example.com` allow-list (`MineskinSkinProvider.isDomainAllowed`).
///
/// Like the mod, `*.example.com` matches any host ending in `.example.com` (so
/// `a.b.example.com`) but not `example.com` itself. Patterns must already be lower-case.
pub fn domain_allowed(host: &str, allowed: &[String]) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    allowed.iter().any(|d| match d.strip_prefix("*.") {
        Some(suffix) => host.len() > suffix.len() + 1 && host.ends_with(&format!(".{suffix}")),
        None => host == *d,
    })
}

/// Filter resolved addresses; any forbidden address in the answer rejects the whole
/// lookup (a name that points at both a public and a private address is hostile).
pub fn check_resolved(host: &str, addrs: &[SocketAddr]) -> Result<(), SkinError> {
    if addrs.is_empty() {
        return Err(SkinError::Http(format!("no addresses for host '{host}'")));
    }
    if addrs.iter().any(|a| is_forbidden_ip(a.ip())) {
        return Err(forbidden_host(host));
    }
    Ok(())
}

/// DNS resolver for reqwest that refuses private answers — closes the DNS-rebinding
/// window because the checked addresses are the ones that get connected to.
#[derive(Clone, Default)]
pub struct GuardedResolver {
    /// Test hook: addresses exempt from the guard.
    exempt: Arc<Vec<IpAddr>>,
    /// Test hook: host names pinned to an address (no DNS).
    pinned: Arc<Vec<(String, IpAddr)>>,
}

impl GuardedResolver {
    pub fn new() -> Self {
        Self::default()
    }

    #[cfg(test)]
    pub(crate) fn with_exempt(exempt: Vec<IpAddr>) -> Self {
        Self { exempt: Arc::new(exempt), pinned: Arc::default() }
    }

    /// Test resolver: `host` resolves to loopback and loopback is exempt from the guard.
    #[cfg(test)]
    pub(crate) fn pinned_loopback(host: &str) -> Self {
        let lo = IpAddr::from([127, 0, 0, 1]);
        Self { exempt: Arc::new(vec![lo]), pinned: Arc::new(vec![(host.to_owned(), lo)]) }
    }

    /// Resolve and validate; returns the usable addresses.
    pub async fn resolve_checked(&self, host: &str, port: u16) -> Result<Vec<SocketAddr>, SkinError> {
        let addrs: Vec<SocketAddr> = match self.pinned.iter().find(|(h, _)| h == host) {
            Some((_, ip)) => vec![SocketAddr::new(*ip, port)],
            None => {
                tokio::net::lookup_host((host, port)).await.map_err(|e| SkinError::Http(format!("cannot resolve '{host}': {e}")))?.collect()
            }
        };
        let relevant: Vec<SocketAddr> = addrs.iter().copied().filter(|a| !self.exempt.contains(&a.ip())).collect();
        if relevant.is_empty() && !addrs.is_empty() {
            return Ok(addrs); // everything exempt (tests only)
        }
        check_resolved(host, &relevant)?;
        Ok(addrs)
    }
}

impl reqwest::dns::Resolve for GuardedResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let this = self.clone();
        Box::pin(async move {
            let addrs =
                this.resolve_checked(name.as_str(), 0).await.map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)?;
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn rejects_private_v4() {
        for s in [
            "127.0.0.1",
            "127.255.255.254",
            "10.0.0.1",
            "10.255.255.255",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "169.254.169.254",
            "0.0.0.0",
            "0.1.2.3",
            "100.64.0.1",
            "100.127.255.255",
            "224.0.0.1",
            "239.255.255.250",
            "255.255.255.255",
            "240.0.0.1",
            "192.0.0.8",
            "192.0.2.5",
            "198.18.0.1",
            "198.19.255.255",
            "198.51.100.7",
            "203.0.113.9",
        ] {
            assert!(is_forbidden_ip(ip(s)), "{s} should be forbidden");
        }
    }

    #[test]
    fn accepts_public_v4() {
        for s in ["8.8.8.8", "1.1.1.1", "172.15.255.255", "172.32.0.1", "100.63.255.255", "100.128.0.1", "93.184.216.34", "198.20.0.1"] {
            assert!(!is_forbidden_ip(ip(s)), "{s} should be allowed");
        }
    }

    #[test]
    fn rejects_private_v6() {
        for s in [
            "::1",
            "::",
            "fe80::1",
            "febf::1",
            "fc00::1",
            "fd12:3456::1",
            "ff02::1",
            "fec0::1",
            "::ffff:127.0.0.1",
            "::ffff:10.1.2.3",
            "::ffff:169.254.169.254",
            "::ffff:0.0.0.0",
            "::127.0.0.1",
            "64:ff9b::7f00:1",
            "64:ff9b::a00:1",
            "2002:7f00:1::1",
            "2002:a9fe:a9fe::1",
            "2001:db8::1",
            "2001:0:4136:e378:8000:63bf:3fff:fdd2",
            "64:ff9b:1::1",
        ] {
            assert!(is_forbidden_ip(ip(s)), "{s} should be forbidden");
        }
    }

    #[test]
    fn accepts_public_v6() {
        for s in ["2606:4700:4700::1111", "2001:4860:4860::8888", "::ffff:8.8.8.8", "64:ff9b::808:808", "2002:808:808::1"] {
            assert!(!is_forbidden_ip(ip(s)), "{s} should be allowed");
        }
    }

    fn url(s: &str) -> Result<(), SkinError> {
        check_url(&Url::parse(s).unwrap())
    }

    #[test]
    fn url_checks() {
        assert!(url("https://example.com/a.png").is_ok());
        assert!(url("http://93.184.216.34/a.png").is_ok());
        assert!(url("http://[2606:4700:4700::1111]/a.png").is_ok());
        for bad in [
            "ftp://example.com/a.png",
            "file:///etc/passwd",
            "gopher://example.com/",
            "https://user:pw@example.com/a.png",
            "http://127.0.0.1/",
            "http://localhost/",
            "http://LOCALHOST./",
            "http://foo.localhost/",
            "http://printer.local/",
            "http://metadata.internal/",
            "http://[::1]/",
            "http://[::ffff:127.0.0.1]/",
            "http://[fe80::1]/",
            "http://169.254.169.254/latest/meta-data",
            "http://0.0.0.0/",
            "http://2130706433/",   // decimal 127.0.0.1
            "http://0x7f.1/",       // hex/short forms normalised by the URL parser
            "http://017700000001/", // octal
            "http://10.0.0.1:8080/",
        ] {
            assert!(url(bad).is_err(), "{bad} should be rejected");
        }
    }

    #[test]
    fn domain_allow_list() {
        let allowed: Vec<String> = vec!["example.com".into(), "*.imgur.com".into()];
        assert!(domain_allowed("example.com", &allowed));
        assert!(domain_allowed("EXAMPLE.com", &allowed));
        assert!(domain_allowed("i.imgur.com", &allowed));
        assert!(domain_allowed("a.b.imgur.com", &allowed));
        assert!(!domain_allowed("imgur.com", &allowed));
        assert!(!domain_allowed("evilimgur.com", &allowed));
        assert!(!domain_allowed("imgur.com.evil.org", &allowed));
        assert!(!domain_allowed("sub.example.com", &allowed));
        assert!(!domain_allowed("anything.com", &[]));
    }

    #[test]
    fn resolved_addresses_are_checked() {
        let ok: SocketAddr = "93.184.216.34:443".parse().unwrap();
        let bad: SocketAddr = "10.0.0.5:443".parse().unwrap();
        assert!(check_resolved("h", &[ok]).is_ok());
        assert!(check_resolved("h", &[ok, bad]).is_err());
        assert!(check_resolved("h", &[]).is_err());
    }

    #[tokio::test]
    async fn resolver_rejects_loopback_names() {
        let r = GuardedResolver::new();
        assert!(r.resolve_checked("localhost", 80).await.is_err());
        let exempt = GuardedResolver::with_exempt(vec![ip("127.0.0.1"), ip("::1")]);
        assert!(exempt.resolve_checked("localhost", 80).await.is_ok());
    }
}
