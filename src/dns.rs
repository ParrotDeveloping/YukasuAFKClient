//! Server address parsing and the `_minecraft._tcp` SRV lookup.

use std::ptr;
use windows_sys::Win32::NetworkManagement::Dns::*;

pub const DEFAULT_PORT: u16 = 25565;

/// Splits `host`, `host:port` or `[ipv6]:port`. The port is `None` when it was not given.
pub fn parse_address(text: &str) -> Result<(String, Option<u16>), String> {
    let text = text.trim().trim_end_matches('/');
    let (host, port) = if let Some(rest) = text.strip_prefix('[') {
        let (host, tail) = rest.split_once(']').ok_or("IPv6 adresi ']' ile bitmeli")?;
        (host, tail.strip_prefix(':'))
    } else if text.matches(':').count() == 1 {
        let (host, port) = text.split_once(':').unwrap();
        (host, Some(port))
    } else {
        (text, None)
    };
    if host.is_empty() || host.contains(char::is_whitespace) {
        return Err("Sunucu adresi geçersiz".into());
    }
    let port = match port {
        Some(p) => Some(p.parse().ok().filter(|p| *p != 0).ok_or("Port 1-65535 arasında olmalı")?),
        None => None,
    };
    Ok((host.to_owned(), port))
}

/// Where to actually connect: follows the SRV record when no port was given.
pub fn resolve(host: &str, port: Option<u16>) -> (String, u16) {
    if let Some(port) = port {
        return (host.to_owned(), port);
    }
    if host.parse::<std::net::IpAddr>().is_ok() || !host.contains('.') {
        return (host.to_owned(), DEFAULT_PORT);
    }
    lookup_srv(host).unwrap_or_else(|| (host.to_owned(), DEFAULT_PORT))
}

fn lookup_srv(host: &str) -> Option<(String, u16)> {
    let name: Vec<u16> = format!("_minecraft._tcp.{host}").encode_utf16().chain([0]).collect();
    let mut records: *mut DNS_RECORDW = ptr::null_mut();
    // SAFETY: `name` is NUL-terminated; on success Windows hands us a record list that we free below.
    unsafe {
        let status = DnsQuery_W(
            name.as_ptr(),
            DNS_TYPE_SRV,
            DNS_QUERY_STANDARD,
            ptr::null_mut(),
            (&raw mut records).cast(),
            ptr::null_mut(),
        );
        if status != 0 {
            return None;
        }
        let mut found = None;
        let mut current = records;
        while !current.is_null() {
            let record = &*current;
            if record.wType == DNS_TYPE_SRV {
                let srv = &record.Data.SRV;
                let len = (0..).take_while(|i| *srv.pNameTarget.add(*i) != 0).count();
                let target = String::from_utf16_lossy(std::slice::from_raw_parts(srv.pNameTarget, len));
                found = Some((target.trim_end_matches('.').to_owned(), srv.wPort));
                break;
            }
            current = record.pNext;
        }
        DnsFree(records.cast(), DnsFreeRecordList);
        found.filter(|(target, port)| !target.is_empty() && *port != 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        assert_eq!(parse_address(" play.x.com "), Ok(("play.x.com".into(), None)));
        assert_eq!(parse_address("1.2.3.4:25570"), Ok(("1.2.3.4".into(), Some(25570))));
        assert_eq!(parse_address("[::1]:5"), Ok(("::1".into(), Some(5))));
        assert_eq!(parse_address("::1"), Ok(("::1".into(), None)));
        assert!(parse_address("x:99999").is_err());
        assert!(parse_address("").is_err());
        assert!(parse_address("a b").is_err());
    }
}
