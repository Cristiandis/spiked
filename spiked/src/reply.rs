//! Takes an HTTP reply apart. Pure, so it can be tested on a PC.
use nxrs::alloc::{format, string::String, vec::Vec};

fn split(reply: &[u8]) -> Option<(&str, &[u8])> {
    let at = reply.windows(4).position(|w| w == b"\r\n\r\n")?;
    Some((core::str::from_utf8(&reply[..at]).ok()?, &reply[at + 4..]))
}

fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().skip(1).find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.eq_ignore_ascii_case(name).then(|| value.trim())
    })
}

/// A header of the reply, if its headers arrived.
pub fn head_value<'a>(reply: &'a [u8], name: &str) -> Option<&'a str> {
    header(split(reply)?.0, name)
}

/// True once every byte announced by `Content-Length` has arrived.
pub fn complete(reply: &[u8]) -> bool {
    split(reply).is_some_and(|(head, body)| {
        header(head, "content-length").and_then(|n| n.parse::<usize>().ok()).is_some_and(|n| body.len() >= n)
    })
}

fn dechunk(mut data: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let end = data.windows(2).position(|w| w == b"\r\n")?;
        let line = core::str::from_utf8(&data[..end]).ok()?;
        let size = usize::from_str_radix(line.split(';').next()?.trim(), 16).ok()?;
        data = &data[end + 2..];
        if size == 0 {
            return Some(out);
        }
        out.extend_from_slice(data.get(..size)?);
        data = data.get(size.checked_add(2)?..)?;
    }
}

/// The status code and the whole body, or why the body cannot be used.
pub fn parse(reply: &[u8]) -> Result<(u16, Vec<u8>), String> {
    let (head, body) = split(reply).ok_or("headers never ended")?;
    let status = head.split(' ').nth(1).and_then(|s| s.parse().ok()).ok_or("no status code")?;
    if let Some(encoding) = header(head, "content-encoding").filter(|e| !e.eq_ignore_ascii_case("identity")) {
        return Err(format!("HTTP {status}, body is {encoding} compressed"));
    }
    if header(head, "transfer-encoding").is_some_and(|e| e.eq_ignore_ascii_case("chunked")) {
        return dechunk(body).map(|body| (status, body)).ok_or_else(|| format!("HTTP {status}, chunked body cut off"));
    }
    match header(head, "content-length").and_then(|n| n.parse::<usize>().ok()) {
        Some(length) => match body.get(..length) {
            Some(body) => Ok((status, body.into())),
            None => Err(format!("HTTP {status}, got {} of {length} body bytes", body.len())),
        },
        None => Ok((status, body.into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_and_chunked() {
        let plain = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}";
        assert!(complete(plain));
        assert_eq!(parse(plain), Ok((200, b"{}".to_vec())));
        let chunked = b"HTTP/1.1 400 Bad\r\nTransfer-Encoding: chunked\r\n\r\n1\r\n{\r\n1;x=y\r\n}\r\n0\r\n\r\n";
        assert_eq!(parse(chunked), Ok((400, b"{}".to_vec())));
    }

    #[test]
    fn reports_what_is_wrong() {
        let short = b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\n{}";
        assert!(!complete(short));
        assert!(parse(short).unwrap_err().contains("2 of 9"));
        assert!(parse(b"HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\n\r\nxx").unwrap_err().contains("gzip"));
        assert!(parse(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n9\r\n{").is_err());
    }
}
