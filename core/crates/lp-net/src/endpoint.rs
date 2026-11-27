//! `host:port` endpoints from Bonjour results or manual entry (architecture §8.5).

use lp_model::{CoreError, Result};
use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::str::FromStr;

/// A peer address: a host name or IP literal plus a TCP port.
///
/// Text form: `host:port`, `1.2.3.4:port`, `[ipv6]:port` or `[fe80::1%en0]:port`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Endpoint {
    /// Host name (e.g. `Mac.local`) or IP literal without brackets (IPv6 may carry `%scope`).
    pub host: String,
    pub port: u16,
}

const MAX_HOST_LEN: usize = 253;

impl Endpoint {
    /// Builds a validated endpoint.
    pub fn new(host: impl Into<String>, port: u16) -> Result<Self> {
        let host = host.into();
        validate_host(&host)?;
        if port == 0 {
            return Err(CoreError::Invalid("port must not be 0".into()));
        }
        Ok(Self { host, port })
    }

    /// The literal socket address if `host` is an IP literal without a scope id.
    pub fn socket_addr(&self) -> Option<SocketAddr> {
        self.host
            .parse::<IpAddr>()
            .ok()
            .map(|ip| SocketAddr::new(ip, self.port))
    }

    /// Resolves the endpoint to socket addresses (DNS / mDNS through the OS resolver).
    pub async fn resolve(&self) -> Result<Vec<SocketAddr>> {
        if let Some(addr) = self.socket_addr() {
            return Ok(vec![addr]);
        }
        let addrs: Vec<SocketAddr> = tokio::net::lookup_host((self.host.as_str(), self.port))
            .await
            .map_err(|e| CoreError::Io(format!("cannot resolve host: {e}")))?
            .collect();
        if addrs.is_empty() {
            return Err(CoreError::Io("host resolved to no addresses".into()));
        }
        Ok(addrs)
    }
}

fn validate_host(host: &str) -> Result<()> {
    if host.is_empty() {
        return Err(CoreError::Invalid("empty host".into()));
    }
    if host.len() > MAX_HOST_LEN {
        return Err(CoreError::Invalid("host name too long".into()));
    }
    if host
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '/' | '[' | ']' | '@'))
    {
        return Err(CoreError::Invalid(
            "host contains invalid characters".into(),
        ));
    }
    Ok(())
}

fn parse_port(s: &str) -> Result<u16> {
    match s.parse::<u16>() {
        Ok(0) | Err(_) => Err(CoreError::Invalid(
            "port must be a number from 1 to 65535".into(),
        )),
        Ok(p) => Ok(p),
    }
}

impl FromStr for Endpoint {
    type Err = CoreError;

    fn from_str(s: &str) -> Result<Self> {
        let s = s.trim();
        if let Some(rest) = s.strip_prefix('[') {
            let (host, after) = rest
                .split_once(']')
                .ok_or_else(|| CoreError::Invalid("missing ']' in IPv6 address".into()))?;
            let port = after
                .strip_prefix(':')
                .ok_or_else(|| CoreError::Invalid("missing port after IPv6 address".into()))?;
            let addr_part = host.split('%').next().unwrap_or_default();
            if addr_part.parse::<std::net::Ipv6Addr>().is_err() {
                return Err(CoreError::Invalid("not an IPv6 address".into()));
            }
            return Endpoint::new(host, parse_port(port)?);
        }
        let (host, port) = s
            .rsplit_once(':')
            .ok_or_else(|| CoreError::Invalid("expected host:port".into()))?;
        if host.contains(':') {
            return Err(CoreError::Invalid(
                "IPv6 addresses must be written as [addr]:port".into(),
            ));
        }
        Endpoint::new(host, parse_port(port)?)
    }
}

impl fmt::Display for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.host.contains(':') {
            write!(f, "[{}]:{}", self.host, self.port)
        } else {
            write!(f, "{}:{}", self.host, self.port)
        }
    }
}

impl From<SocketAddr> for Endpoint {
    fn from(a: SocketAddr) -> Self {
        Self {
            host: a.ip().to_string(),
            port: a.port(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Case: parse "192.168.1.20:52011", "Wens-Mac.local:7000", " [::1]:80 ", "[fe80::1%en0]:5000".
    // Expected: IPv4 gives host/port and a socket_addr; the .local name has socket_addr None; IPv6 hosts
    // are "::1" and "fe80::1%en0" and display back in brackets.
    #[test]
    fn parses_common_forms() {
        let e: Endpoint = "192.168.1.20:52011".parse().unwrap();
        assert_eq!(
            e,
            Endpoint {
                host: "192.168.1.20".into(),
                port: 52011
            }
        );
        assert_eq!(e.socket_addr(), Some("192.168.1.20:52011".parse().unwrap()));

        let e: Endpoint = "Wens-Mac.local:7000".parse().unwrap();
        assert_eq!(e.host, "Wens-Mac.local");
        assert_eq!(e.socket_addr(), None);

        let e: Endpoint = " [::1]:80 ".parse().unwrap();
        assert_eq!(e.host, "::1");
        assert_eq!(e.to_string(), "[::1]:80");

        let e: Endpoint = "[fe80::1%en0]:5000".parse().unwrap();
        assert_eq!(e.host, "fe80::1%en0");
        assert_eq!(e.to_string(), "[fe80::1%en0]:5000");
    }

    // Case: 14 malformed strings (empty, no/zero/out-of-range/non-numeric port, bare IPv6, bad chars, user@)
    // and a 254-character host.
    // Expected: every parse and Endpoint::new returns Err.
    #[test]
    fn rejects_bad_input() {
        for bad in [
            "",
            "host",
            "host:",
            "host:0",
            "host:65536",
            "host:x",
            ":80",
            "::1:80",
            "[::1]",
            "[::1]80",
            "[nope]:80",
            "a b:80",
            "a/b:80",
            "user@host:80",
        ] {
            assert!(
                bad.parse::<Endpoint>().is_err(),
                "{bad:?} should be rejected"
            );
        }
        assert!(Endpoint::new("x".repeat(254), 1).is_err());
    }

    // Case: parse then display "10.0.0.1:1", "mac.local:65535", "[2001:db8::1]:443"; Endpoint from SocketAddr [::1]:9.
    // Expected: each string displays unchanged; the SocketAddr displays "[::1]:9".
    #[test]
    fn display_round_trips() {
        for s in ["10.0.0.1:1", "mac.local:65535", "[2001:db8::1]:443"] {
            assert_eq!(s.parse::<Endpoint>().unwrap().to_string(), s);
        }
        let a: SocketAddr = "[::1]:9".parse().unwrap();
        assert_eq!(Endpoint::from(a).to_string(), "[::1]:9");
    }

    // Case: resolve "127.0.0.1:9", "[::1]:9" and "localhost:9".
    // Expected: the literals give exactly [127.0.0.1:9] and [[::1]:9]; localhost gives at least
    // one address, every one loopback with port 9, and among them 127.0.0.1:9 or [::1]:9.
    #[tokio::test]
    async fn resolves_literals_and_localhost() {
        let v4: SocketAddr = "127.0.0.1:9".parse().unwrap();
        let v6: SocketAddr = "[::1]:9".parse().unwrap();
        let e: Endpoint = "127.0.0.1:9".parse().unwrap();
        assert_eq!(e.resolve().await.unwrap(), vec![v4]);
        let e: Endpoint = "[::1]:9".parse().unwrap();
        assert_eq!(e.resolve().await.unwrap(), vec![v6]);
        let e: Endpoint = "localhost:9".parse().unwrap();
        let addrs = e.resolve().await.unwrap();
        assert!(!addrs.is_empty(), "localhost resolved to nothing");
        assert!(
            addrs.iter().all(|a| a.ip().is_loopback() && a.port() == 9),
            "{addrs:?}"
        );
        assert!(addrs.contains(&v4) || addrs.contains(&v6), "{addrs:?}");
    }
}
