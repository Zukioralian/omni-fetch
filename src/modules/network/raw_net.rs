//! Non-blocking raw socket DNS and HTTP/1.0 helpers bounded by a strict wall-clock deadline.

use std::net::Ipv4Addr;
use std::time::Instant;

struct Fd(libc::c_int);
impl Drop for Fd {
    fn drop(&mut self) {
        if self.0 >= 0 {
            unsafe {
                libc::close(self.0);
            }
        }
    }
}

#[inline]
fn remaining_ms(deadline: Instant) -> libc::c_int {
    let now = Instant::now();
    if now >= deadline {
        0
    } else {
        let ms = deadline.duration_since(now).as_millis();
        ms.min(libc::c_int::MAX as u128).max(1) as libc::c_int
    }
}

fn socket_nonblock(domain: libc::c_int, socktype: libc::c_int) -> libc::c_int {
    #[cfg(linux_like)]
    {
        unsafe {
            libc::socket(
                domain,
                socktype | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
                0,
            )
        }
    }
    #[cfg(not(linux_like))]
    {
        let fd = unsafe { libc::socket(domain, socktype, 0) };
        if fd < 0 {
            return fd;
        }
        unsafe {
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            let flags = libc::fcntl(fd, libc::F_GETFL, 0);
            if flags >= 0 {
                libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
            }
        }
        fd
    }
}

fn make_sockaddr_in(ip: Ipv4Addr, port: u16) -> libc::sockaddr_in {
    let mut sa: libc::sockaddr_in = unsafe { std::mem::zeroed() };
    sa.sin_family = libc::AF_INET as libc::sa_family_t;
    sa.sin_port = port.to_be();
    sa.sin_addr = libc::in_addr {
        s_addr: u32::from_ne_bytes(ip.octets()),
    };
    sa
}

fn build_dns_a_query(host: &str, tx_id: u16, buf: &mut [u8; 512]) -> Option<usize> {
    let host = host.trim().trim_end_matches('.');
    if host.is_empty() || host.len() > 253 {
        return None;
    }
    buf[0..2].copy_from_slice(&tx_id.to_be_bytes());
    buf[2..4].copy_from_slice(&0x0100u16.to_be_bytes()); // RD=1
    buf[4..6].copy_from_slice(&1u16.to_be_bytes()); // QDCOUNT=1
    buf[6..12].fill(0);

    let mut pos = 12usize;
    for label in host.split('.') {
        let len = label.len();
        if len == 0
            || len > 63
            || pos + 1 + len + 5 > buf.len()
            || label.starts_with('-')
            || label.ends_with('-')
            || !label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return None;
        }
        buf[pos] = len as u8;
        pos += 1;
        buf[pos..pos + len].copy_from_slice(label.as_bytes());
        pos += len;
    }
    buf[pos] = 0;
    pos += 1;
    buf[pos..pos + 2].copy_from_slice(&1u16.to_be_bytes()); // QTYPE = A
    buf[pos + 2..pos + 4].copy_from_slice(&1u16.to_be_bytes()); // QCLASS = IN
    Some(pos + 4)
}

/// Decode a possibly-compressed DNS name. Compression pointers
/// must point backwards (to a prior occurrence, as the RFC
/// requires), reserved label types are rejected, and the total
/// length is bounded — a crafted packet cannot loop the decoder
/// or smuggle a name the question never asked about.
fn decode_dns_name(pkt: &[u8], start: usize) -> Option<(String, usize)> {
    let mut name = String::new();
    let mut off = start;
    let mut next: Option<usize> = None;
    for _ in 0..32 {
        let len = *pkt.get(off)? as usize;
        if len == 0 {
            return Some((name, next.unwrap_or(off + 1)));
        }
        if len & 0xC0 == 0xC0 {
            let target = ((len & 0x3F) << 8) | *pkt.get(off + 1)? as usize;
            if target >= off {
                return None;
            }
            if next.is_none() {
                next = Some(off + 2);
            }
            off = target;
            continue;
        }
        if len & 0xC0 != 0 || len > 63 {
            return None;
        }
        let label = pkt.get(off + 1..off + 1 + len)?;
        if !name.is_empty() {
            name.push('.');
        }
        name.push_str(std::str::from_utf8(label).ok()?);
        if name.len() > 253 {
            return None;
        }
        off += 1 + len;
    }
    None
}

fn plausible_a_record(ip: Ipv4Addr) -> bool {
    !ip.is_unspecified() && !ip.is_multicast() && !ip.is_broadcast() && ip.octets()[0] != 0
}

/// Validate a DNS response against the query we sent: transaction
/// id, QR/opcode/TC/RCODE, exactly one question matching the host
/// and A/IN, and an A record owned by the host or by a CNAME chain
/// starting at it. Anything else is treated as no answer, so a
/// spoofed or unrelated packet cannot supply the address.
fn parse_dns_a_response(pkt: &[u8], tx_id: u16, host: &str) -> Option<Ipv4Addr> {
    if pkt.len() < 12 || pkt[0..2] != tx_id.to_be_bytes() {
        return None;
    }
    // QR=1, opcode=0, TC=0; RCODE=0.
    if pkt[2] & 0x80 == 0 || pkt[2] & 0x78 != 0 || pkt[2] & 0x02 != 0 || pkt[3] & 0x0F != 0 {
        return None;
    }
    let qdcount = u16::from_be_bytes([pkt[4], pkt[5]]);
    let ancount = u16::from_be_bytes([pkt[6], pkt[7]]);
    if qdcount != 1 || ancount == 0 || ancount > 64 {
        return None;
    }
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    let (qname, mut off) = decode_dns_name(pkt, 12)?;
    if qname.to_ascii_lowercase() != host {
        return None;
    }
    let qtype = u16::from_be_bytes([*pkt.get(off)?, *pkt.get(off + 1)?]);
    let qclass = u16::from_be_bytes([*pkt.get(off + 2)?, *pkt.get(off + 3)?]);
    if qtype != 1 || qclass != 1 {
        return None;
    }
    off += 4;

    let mut cnames: Vec<(String, String)> = Vec::new();
    let mut addresses: Vec<(String, Ipv4Addr)> = Vec::new();
    for _ in 0..ancount {
        let (owner, after_name) = decode_dns_name(pkt, off)?;
        off = after_name;
        if off + 10 > pkt.len() {
            return None;
        }
        let rtype = u16::from_be_bytes([pkt[off], pkt[off + 1]]);
        let rclass = u16::from_be_bytes([pkt[off + 2], pkt[off + 3]]);
        let rdlen = u16::from_be_bytes([pkt[off + 8], pkt[off + 9]]) as usize;
        off += 10;
        let rdata = pkt.get(off..off + rdlen)?;
        if rclass == 1 {
            match rtype {
                1 if rdlen == 4 => {
                    let ip = Ipv4Addr::new(rdata[0], rdata[1], rdata[2], rdata[3]);
                    if plausible_a_record(ip) {
                        addresses.push((owner.to_ascii_lowercase(), ip));
                    }
                }
                5 => {
                    let (target, _) = decode_dns_name(pkt, off)?;
                    cnames.push((owner.to_ascii_lowercase(), target.to_ascii_lowercase()));
                }
                _ => {}
            }
        }
        off += rdlen;
    }

    // Follow the CNAME chain from the queried name.
    let mut current = host;
    for _ in 0..8 {
        if let Some((_, ip)) = addresses.iter().find(|(owner, _)| *owner == current) {
            return Some(*ip);
        }
        let (_, target) = cnames.iter().find(|(owner, _)| *owner == current)?;
        current = target.clone();
    }
    None
}

/// Sends a single DNS A-record query concurrently to all `servers` over one non-blocking UDP socket,
/// returning the first valid IPv4 answer before `deadline`.
pub fn dns_query_a_servers(
    host: &str,
    servers: &[Ipv4Addr],
    deadline: Instant,
) -> Option<Ipv4Addr> {
    if servers.is_empty() || Instant::now() >= deadline {
        return None;
    }
    // Transaction id from time+pid: a predictable id plus an
    // ephemeral port is the only thing between us and a spoofed
    // answer, so do not make it a constant function of the pid.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let tx_id = ((nanos >> 8) as u16) ^ (unsafe { libc::getpid() } as u16).rotate_left(5) ^ 0xA55A;
    let mut qbuf = [0u8; 512];
    let qlen = build_dns_a_query(host, tx_id, &mut qbuf)?;

    let sock = Fd(socket_nonblock(libc::AF_INET, libc::SOCK_DGRAM));
    if sock.0 < 0 {
        return None;
    }

    let mut sent_any = false;
    for &srv in servers {
        let sa = make_sockaddr_in(srv, 53);
        let n = unsafe {
            libc::sendto(
                sock.0,
                qbuf.as_ptr() as *const libc::c_void,
                qlen,
                0,
                &sa as *const libc::sockaddr_in as *const libc::sockaddr,
                std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
            )
        };
        if n > 0 {
            sent_any = true;
        }
    }
    if !sent_any {
        return None;
    }

    let mut rbuf = [0u8; 512];
    loop {
        let rem = remaining_ms(deadline);
        if rem <= 0 {
            return None;
        }
        let mut pfd = libc::pollfd {
            fd: sock.0,
            events: libc::POLLIN,
            revents: 0,
        };
        let rc = unsafe { libc::poll(&mut pfd, 1, rem) };
        if rc < 0 {
            if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            return None;
        }
        if rc == 0 {
            return None;
        }
        if (pfd.revents & (libc::POLLIN | libc::POLLERR)) != 0 {
            let mut from: libc::sockaddr_in = unsafe { std::mem::zeroed() };
            let mut from_len = std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t;
            let n = unsafe {
                libc::recvfrom(
                    sock.0,
                    rbuf.as_mut_ptr() as *mut libc::c_void,
                    rbuf.len(),
                    0,
                    &mut from as *mut libc::sockaddr_in as *mut libc::sockaddr,
                    &mut from_len,
                )
            };
            // Only answers from a server we queried, from port 53,
            // are considered; anything else is dropped and we keep
            // waiting for a genuine answer until the deadline.
            let source_ok = from.sin_family == libc::AF_INET as libc::sa_family_t
                && u16::from_be(from.sin_port) == 53
                && servers.contains(&Ipv4Addr::from(from.sin_addr.s_addr.to_ne_bytes()));
            if n > 0
                && source_ok
                && let Some(ip) = parse_dns_a_response(&rbuf[..n as usize], tx_id, host)
            {
                return Some(ip);
            }
        }
        if Instant::now() >= deadline {
            return None;
        }
    }
}

/// Nameservers from resolv.conf content: exact `nameserver`
/// keyword, comments stripped, at most four (glibc uses three),
/// literal IPv4 only.
fn parse_nameservers(content: &str) -> Vec<Ipv4Addr> {
    let mut servers = Vec::with_capacity(4);
    for line in content.lines() {
        let line = line.split(['#', ';']).next().unwrap_or("").trim();
        let mut parts = line.split_whitespace();
        if parts.next() == Some("nameserver")
            && let Some(tok) = parts.next()
            && let Ok(ip) = tok.parse::<Ipv4Addr>()
            && !servers.contains(&ip)
            && servers.len() < 4
        {
            servers.push(ip);
        }
    }
    servers
}

/// /etc/hosts lookup: a configured LAN hostname should resolve
/// locally instead of leaking to (or failing at) a DNS server.
fn parse_hosts(content: &str, host: &str) -> Option<Ipv4Addr> {
    for line in content.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let mut parts = line.split_whitespace();
        let Some(ip) = parts.next().and_then(|tok| tok.parse::<Ipv4Addr>().ok()) else {
            continue;
        };
        if parts.any(|name| name.eq_ignore_ascii_case(host)) {
            return Some(ip);
        }
    }
    None
}

/// Resolves an IPv4 address via /etc/hosts, then the resolv.conf
/// nameservers raced simultaneously. There is deliberately no
/// public-DNS fallback: when resolv.conf has no usable IPv4 server
/// (IPv6-only, split DNS), silently querying 1.1.1.1/8.8.8.8 would
/// leak the query and bypass local policy.
pub fn resolve_ipv4_deadline(host: &str, deadline: Instant) -> Option<Ipv4Addr> {
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        return Some(ip);
    }
    if let Some(content) = crate::utils::read_to_string("/etc/hosts")
        && let Some(ip) = parse_hosts(&content, host.trim().trim_end_matches('.'))
    {
        return Some(ip);
    }
    let servers = crate::utils::read_to_string("/etc/resolv.conf")
        .map(|content| parse_nameservers(&content))
        .unwrap_or_default();
    if servers.is_empty() {
        return None;
    }
    dns_query_a_servers(host, &servers, deadline)
}

/// Decode a chunked transfer body. `None` on any framing error or
/// truncation — a partial chunk is not a usable answer.
fn decode_chunked(body: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut rest = body;
    loop {
        let line_end = rest.windows(2).position(|w| w == b"\r\n")?;
        let size_text = std::str::from_utf8(&rest[..line_end]).ok()?;
        let size = usize::from_str_radix(size_text.split(';').next()?.trim(), 16).ok()?;
        rest = &rest[line_end + 2..];
        if size == 0 {
            return Some(out);
        }
        if rest.len() < size + 2 || &rest[size..size + 2] != b"\r\n" {
            return None;
        }
        out.extend_from_slice(&rest[..size]);
        if out.len() > 4096 {
            return None;
        }
        rest = &rest[size + 2..];
    }
}

/// Validate and extract an HTTP response body: exact `HTTP/1.x 200`
/// status (the old `contains(" 200")` accepted `404 ... 200` and
/// `2000`), Content-Length honoured, chunked framing decoded, and
/// a body that ends without EOF or a satisfied length is rejected
/// as truncated instead of being shown half-finished. The result
/// is sanitized external text.
fn parse_http_response(resp: &[u8], eof: bool) -> Option<String> {
    let split = resp.windows(4).position(|w| w == b"\r\n\r\n")?;
    let headers = std::str::from_utf8(&resp[..split]).ok()?;
    let body = &resp[split + 4..];
    let mut lines = headers.lines();
    let status = lines.next()?;
    let mut status_parts = status.split_ascii_whitespace();
    let version = status_parts.next()?;
    if !matches!(version, "HTTP/1.0" | "HTTP/1.1") || status_parts.next() != Some("200") {
        return None;
    }
    let mut content_length: Option<usize> = None;
    let mut chunked = false;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            content_length = value.parse().ok();
        } else if name.eq_ignore_ascii_case("transfer-encoding")
            && value.to_ascii_lowercase().contains("chunked")
        {
            chunked = true;
        }
    }
    let body_bytes: Vec<u8> = if chunked {
        decode_chunked(body)?
    } else if let Some(length) = content_length {
        if body.len() < length {
            return None; // truncated
        }
        body[..length].to_vec()
    } else if eof {
        body.to_vec()
    } else {
        return None; // no length and no EOF: cannot trust completeness
    };
    let text = std::str::from_utf8(&body_bytes).ok()?;
    let text = crate::utils::sanitize_external_text(text);
    if text.is_empty() || text.len() > 2048 {
        None
    } else {
        Some(text)
    }
}

/// Non-blocking TCP connect + HTTP/1.0 GET strictly bounded by `deadline`.
pub fn http_get_ipv4(
    ip: Ipv4Addr,
    port: u16,
    host_header: &str,
    path: &str,
    deadline: Instant,
) -> Option<String> {
    if Instant::now() >= deadline {
        return None;
    }
    // Config-supplied host/path go into the request line verbatim:
    // reject anything that could break out of it (CRLF injection).
    let clean = |text: &str| !text.is_empty() && text.bytes().all(|b| b > b' ' && b != 0x7f);
    if !clean(host_header) || !clean(path) || !path.starts_with('/') {
        return None;
    }

    let sock = Fd(socket_nonblock(libc::AF_INET, libc::SOCK_STREAM));
    if sock.0 < 0 {
        return None;
    }

    let one: libc::c_int = 1;
    unsafe {
        libc::setsockopt(
            sock.0,
            libc::IPPROTO_TCP,
            libc::TCP_NODELAY,
            &one as *const _ as *const libc::c_void,
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        );
    }

    let sa = make_sockaddr_in(ip, port);
    let conn_rc = unsafe {
        libc::connect(
            sock.0,
            &sa as *const libc::sockaddr_in as *const libc::sockaddr,
            std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
        )
    };
    if conn_rc < 0 {
        let err = std::io::Error::last_os_error().raw_os_error();
        if err != Some(libc::EINPROGRESS) {
            return None;
        }
        loop {
            let rem = remaining_ms(deadline);
            if rem <= 0 {
                return None;
            }
            let mut pfd = libc::pollfd {
                fd: sock.0,
                events: libc::POLLOUT,
                revents: 0,
            };
            let rc = unsafe { libc::poll(&mut pfd, 1, rem) };
            if rc < 0 {
                if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                return None;
            }
            if rc == 0 {
                return None;
            }
            let mut so_err: libc::c_int = 0;
            let mut slen = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
            let gsrc = unsafe {
                libc::getsockopt(
                    sock.0,
                    libc::SOL_SOCKET,
                    libc::SO_ERROR,
                    &mut so_err as *mut _ as *mut libc::c_void,
                    &mut slen,
                )
            };
            if gsrc < 0 || so_err != 0 {
                return None;
            }
            break;
        }
    }

    let req = format!(
        "GET {} HTTP/1.0\r\nHost: {}\r\nUser-Agent: curl/8.0\r\nConnection: close\r\n\r\n",
        path, host_header
    );
    let req_bytes = req.as_bytes();
    let mut sent = 0usize;
    while sent < req_bytes.len() {
        let rem = remaining_ms(deadline);
        if rem <= 0 {
            return None;
        }
        let mut pfd = libc::pollfd {
            fd: sock.0,
            events: libc::POLLOUT,
            revents: 0,
        };
        let rc = unsafe { libc::poll(&mut pfd, 1, rem) };
        if rc <= 0 {
            if rc < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            return None;
        }
        let n = unsafe {
            libc::send(
                sock.0,
                req_bytes[sent..].as_ptr() as *const libc::c_void,
                req_bytes.len() - sent,
                libc::MSG_NOSIGNAL,
            )
        };
        if n > 0 {
            sent += n as usize;
        } else if n < 0 {
            let e = std::io::Error::last_os_error().raw_os_error();
            if e == Some(libc::EAGAIN) || e == Some(libc::EWOULDBLOCK) || e == Some(libc::EINTR) {
                continue;
            }
            return None;
        } else {
            return None;
        }
    }

    let mut resp_buf = [0u8; 4096];
    let mut total = 0usize;
    let mut eof = false;
    while total < resp_buf.len() {
        let rem = remaining_ms(deadline);
        if rem <= 0 {
            break;
        }
        let mut pfd = libc::pollfd {
            fd: sock.0,
            events: libc::POLLIN,
            revents: 0,
        };
        let rc = unsafe { libc::poll(&mut pfd, 1, rem) };
        if rc < 0 {
            if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            break;
        }
        if pfd.revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) == 0 && rc > 0 {
            break;
        }
        if rc == 0 {
            break;
        }
        let n = unsafe {
            libc::recv(
                sock.0,
                resp_buf[total..].as_mut_ptr() as *mut libc::c_void,
                resp_buf.len() - total,
                0,
            )
        };
        if n > 0 {
            total += n as usize;
        } else if n == 0 {
            eof = true;
            break; // EOF
        } else {
            let e = std::io::Error::last_os_error().raw_os_error();
            if e == Some(libc::EAGAIN) || e == Some(libc::EWOULDBLOCK) || e == Some(libc::EINTR) {
                continue;
            }
            break;
        }
    }

    parse_http_response(&resp_buf[..total], eof)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dns_response(qname: &str, answers: &[(u8, &[u8])]) -> Vec<u8> {
        // Header: id 0x1234, QR+RD+RA, qd=1, an=answers.len()
        let mut pkt = vec![0x12, 0x34, 0x81, 0x80, 0, 1];
        pkt.extend_from_slice(&(answers.len() as u16).to_be_bytes());
        pkt.extend_from_slice(&[0, 0, 0, 0]);
        for label in qname.split('.') {
            pkt.push(label.len() as u8);
            pkt.extend_from_slice(label.as_bytes());
        }
        pkt.push(0);
        pkt.extend_from_slice(&[0, 1, 0, 1]); // A IN
        for (rtype, rdata) in answers {
            pkt.extend_from_slice(&[0xC0, 0x0C]); // pointer to qname
            pkt.extend_from_slice(&[0, *rtype, 0, 1, 0, 0, 0, 60]);
            pkt.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
            pkt.extend_from_slice(rdata);
        }
        pkt
    }

    #[test]
    fn dns_response_validation() {
        let pkt = dns_response("example.com", &[(1, &[93, 184, 216, 34])]);
        assert_eq!(
            parse_dns_a_response(&pkt, 0x1234, "example.com"),
            Some(Ipv4Addr::new(93, 184, 216, 34))
        );
        // Wrong id, wrong question, truncated flag, error rcode.
        assert_eq!(parse_dns_a_response(&pkt, 0x9999, "example.com"), None);
        assert_eq!(parse_dns_a_response(&pkt, 0x1234, "other.com"), None);
        let mut tc = pkt.clone();
        tc[2] |= 0x02;
        assert_eq!(parse_dns_a_response(&tc, 0x1234, "example.com"), None);
        let mut nx = pkt.clone();
        nx[3] = 0x83;
        assert_eq!(parse_dns_a_response(&nx, 0x1234, "example.com"), None);
        // Unspecified address is not an answer.
        let pkt = dns_response("example.com", &[(1, &[0, 0, 0, 0])]);
        assert_eq!(parse_dns_a_response(&pkt, 0x1234, "example.com"), None);
    }

    #[test]
    fn dns_cname_chain_and_pointer_loops() {
        // CNAME example.com -> cdn.example.net, then A for the target
        // (owner written out in full).
        let mut pkt = dns_response("example.com", &[]);
        pkt[7] = 2; // ancount
        // Answer 1: CNAME to cdn.example.net
        pkt.extend_from_slice(&[0xC0, 0x0C, 0, 5, 0, 1, 0, 0, 0, 60]);
        let target: &[u8] = b"\x03cdn\x07example\x03net\x00";
        pkt.extend_from_slice(&(target.len() as u16).to_be_bytes());
        pkt.extend_from_slice(target);
        // Answer 2: A owned by cdn.example.net
        pkt.extend_from_slice(target);
        pkt.extend_from_slice(&[0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 203, 0, 113, 7]);
        assert_eq!(
            parse_dns_a_response(&pkt, 0x1234, "example.com"),
            Some(Ipv4Addr::new(203, 0, 113, 7))
        );
        // Forward compression pointer (loop) is rejected.
        let mut pkt = dns_response("example.com", &[(1, &[1, 2, 3, 4])]);
        let answer_at = pkt.len() - 16;
        pkt[answer_at] = 0xC0;
        pkt[answer_at + 1] = (answer_at + 2) as u8;
        assert_eq!(parse_dns_a_response(&pkt, 0x1234, "example.com"), None);
    }

    #[test]
    fn http_response_validation() {
        let ok = b"HTTP/1.0 200 OK\r\nContent-Length: 5\r\n\r\nhello";
        assert_eq!(parse_http_response(ok, false).as_deref(), Some("hello"));
        // Status must be exactly 200.
        let bad = b"HTTP/1.0 404 Not Found 200\r\n\r\nnope";
        assert_eq!(parse_http_response(bad, true), None);
        let bad = b"HTTP/1.1 2000 Weird\r\n\r\nnope";
        assert_eq!(parse_http_response(bad, true), None);
        // Truncated Content-Length body.
        let bad = b"HTTP/1.0 200 OK\r\nContent-Length: 10\r\n\r\nshort";
        assert_eq!(parse_http_response(bad, true), None);
        // No length and no EOF: completeness unknowable.
        let bad = b"HTTP/1.0 200 OK\r\n\r\npartial";
        assert_eq!(parse_http_response(bad, false), None);
        assert_eq!(parse_http_response(bad, true).as_deref(), Some("partial"));
        // Chunked framing is decoded, not shown raw.
        let chunked =
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n";
        assert_eq!(
            parse_http_response(chunked, false).as_deref(),
            Some("hello")
        );
        // Terminal sequences in the body are stripped.
        let evil = b"HTTP/1.0 200 OK\r\n\r\n\x1b[31mSunny\x1b[0m\n";
        assert_eq!(parse_http_response(evil, true).as_deref(), Some("Sunny"));
    }

    #[test]
    fn nameserver_and_hosts_parsing() {
        let servers = parse_nameservers(
            "# c\nnameserver 1.1.1.1\nnameserverfoo 9.9.9.9\nnameserver 8.8.8.8 # x\n",
        );
        assert_eq!(
            servers,
            [Ipv4Addr::new(1, 1, 1, 1), Ipv4Addr::new(8, 8, 8, 8)]
        );
        assert_eq!(
            parse_hosts("127.0.0.1 localhost\n192.168.1.2 nas.lan nas\n", "NAS"),
            Some(Ipv4Addr::new(192, 168, 1, 2))
        );
    }
}
