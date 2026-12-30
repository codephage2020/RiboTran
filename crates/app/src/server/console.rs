//! Embedded, offline API console. Only static files are public to loopback browsers.
//! The page calls the same authenticated, schema-validated endpoints as other clients.
use super::{Tool, valid_host_header};
use std::collections::BTreeMap;
use std::io::Write;
use std::net::TcpStream;

pub(super) struct Asset {
    media: &'static str,
    data: &'static [u8],
}

pub(super) fn asset(path: &str) -> Option<Asset> {
    let (media, data): (&str, &[u8]) = match path {
        "/console" | "/console/" => ("text/html; charset=utf-8", include_bytes!("console.html")),
        "/console/style.css" => ("text/css; charset=utf-8", include_bytes!("console.css")),
        "/console/client.js" => (
            "text/javascript; charset=utf-8",
            include_bytes!("../../../../pages/open-service.js"),
        ),
        "/console/app.js" => (
            "text/javascript; charset=utf-8",
            include_bytes!("console.js"),
        ),
        "/console/brand.svg" => (
            "image/svg+xml",
            include_bytes!("../../../../packaging/icons/RiboTran.svg"),
        ),
        _ => return None,
    };
    Some(Asset { media, data })
}

impl Asset {
    pub(super) fn write(&self, stream: &mut TcpStream) -> std::io::Result<()> {
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\n\
             Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n\
             Cross-Origin-Resource-Policy: same-origin\r\nReferrer-Policy: no-referrer\r\n\
             Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' blob: data:; media-src blob:; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'\r\n\
             Connection: close\r\n\r\n",
            self.media,
            self.data.len()
        )?;
        stream.write_all(self.data)
    }
}

pub(super) fn same_origin(
    headers: &BTreeMap<String, String>,
    host: &str,
    port: u16,
    peer_loopback: bool,
) -> bool {
    if !peer_loopback || !valid_host_header(host, port, false) {
        return false;
    }
    // POSTs normally carry Origin. A same-origin GET may have only Fetch Metadata.
    let site = headers.get("sec-fetch-site").map(String::as_str);
    if site.is_some_and(|value| value != "same-origin") {
        return false;
    }
    match headers.get("origin") {
        Some(origin) => origin.eq_ignore_ascii_case(&format!("http://{host}")),
        None => site == Some("same-origin"),
    }
}

pub(super) fn accepts(method: &str, path: &str) -> bool {
    match method {
        "GET" => matches!(path, "/openapi.json" | "/skill.md"),
        "POST" => path
            .strip_prefix("/v1")
            .is_some_and(|path| Tool::exposed(false).any(|tool| tool.path() == path)),
        _ => false,
    }
}
