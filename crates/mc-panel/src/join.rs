//! Addresses players use to join an instance: this machine, the local network, the internet.

use std::net::Ipv4Addr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Public-IP lookups are cached this long (one outbound request per period at most).
const PUBLIC_TTL: Duration = Duration::from_secs(600);
/// Plain-text "what is my IP" services, tried in order.
const PUBLIC_IP_SERVICES: &[&str] = &["https://api.ipify.org", "https://checkip.amazonaws.com"];

/// Interfaces that are never a LAN address players can reach (containers, VMs, VPN taps).
fn virtual_iface(name: &str) -> bool {
    ["lo", "docker", "br-", "virbr", "veth", "podman", "cni", "flannel", "vmnet", "vboxnet"].iter().any(|p| name.starts_with(p))
}

/// Non-loopback IPv4 addresses of real interfaces, private (RFC 1918) ones first.
pub fn local_ipv4() -> Vec<Ipv4Addr> {
    let mut out: Vec<Ipv4Addr> = Vec::new();
    let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs allocates a list we only read and then free with freeifaddrs.
    if unsafe { libc::getifaddrs(&mut ifap) } != 0 {
        return out;
    }
    let mut cur = ifap;
    while !cur.is_null() {
        // SAFETY: `cur` is a node of the list returned by getifaddrs (valid until freeifaddrs).
        let ifa = unsafe { &*cur };
        cur = ifa.ifa_next;
        if ifa.ifa_addr.is_null() || ifa.ifa_name.is_null() {
            continue;
        }
        // SAFETY: non-null, NUL-terminated interface name owned by the list.
        let name = unsafe { std::ffi::CStr::from_ptr(ifa.ifa_name) }.to_string_lossy();
        // SAFETY: ifa_addr is non-null; sa_family tells which sockaddr variant it is.
        if virtual_iface(&name) || i32::from(unsafe { (*ifa.ifa_addr).sa_family }) != libc::AF_INET {
            continue;
        }
        // SAFETY: AF_INET addresses are sockaddr_in.
        let sin = unsafe { &*(ifa.ifa_addr as *const libc::sockaddr_in) };
        let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
        if !ip.is_loopback() && !ip.is_link_local() && !ip.is_unspecified() && !out.contains(&ip) {
            out.push(ip);
        }
    }
    // SAFETY: frees the list obtained above exactly once.
    unsafe { libc::freeifaddrs(ifap) };
    out.sort_by_key(|ip| (!ip.is_private(), *ip));
    out
}

static PUBLIC: Mutex<Option<(Instant, Result<Ipv4Addr, String>)>> = Mutex::new(None);

/// This host's public IPv4 address as seen from the internet (cached for 10 minutes).
pub async fn public_ipv4(http: &reqwest::Client) -> Result<Ipv4Addr, String> {
    if let Some((at, r)) = PUBLIC.lock().ok().and_then(|g| g.clone())
        && at.elapsed() < PUBLIC_TTL
    {
        return r;
    }
    let mut err = String::from("no lookup service answered");
    let mut found = None;
    for url in PUBLIC_IP_SERVICES {
        match http.get(*url).timeout(Duration::from_secs(5)).send().await {
            Ok(resp) if resp.status().is_success() => match resp.text().await {
                Ok(t) => match t.trim().parse::<Ipv4Addr>() {
                    Ok(ip) => {
                        found = Some(ip);
                        break;
                    }
                    Err(_) => err = format!("{url} returned an unexpected answer"),
                },
                Err(e) => err = format!("{url}: {e}"),
            },
            Ok(resp) => err = format!("{url}: HTTP {}", resp.status()),
            Err(e) => err = format!("{url}: {e}"),
        }
    }
    let r = found.ok_or(err);
    if let Ok(mut g) = PUBLIC.lock() {
        *g = Some((Instant::now(), r.clone()));
    }
    r
}

/// `host` or `host:port` (Minecraft's default port 25565 is implied by clients).
pub fn address(host: &str, port: u16) -> String {
    if port == 25565 { host.to_string() } else { format!("{host}:{port}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_omits_default_port() {
        assert_eq!(address("1.2.3.4", 25565), "1.2.3.4");
        assert_eq!(address("1.2.3.4", 25570), "1.2.3.4:25570");
    }

    #[test]
    fn local_addresses_are_real_interfaces() {
        let v = local_ipv4();
        assert!(v.iter().all(|ip| !ip.is_loopback() && !ip.is_link_local()));
        assert!(virtual_iface("docker0") && virtual_iface("lo") && !virtual_iface("eth0") && !virtual_iface("wlp2s0"));
    }
}
