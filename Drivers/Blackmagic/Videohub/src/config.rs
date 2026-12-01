use rustls::{
    ClientConfig, RootCertStore,
    pki_types::{CertificateDer, pem::PemObject},
};
use std::{
    net::{Ipv4Addr, Ipv6Addr},
    path::Path,
    sync::Arc,
};
use tokio_tungstenite::tungstenite::{
    client::IntoClientRequest,
    http::{HeaderValue, Request},
};
use uuid::Uuid;

use crate::log::Level;

// Intentionally not Debug: the opening request contains the site credential.
pub struct Config {
    pub host: String,
    pub port: u16,
    pub node: Uuid,
    pub request: Request<()>,
    pub tls: Arc<ClientConfig>,
    pub level: Level,
}

fn site_url(raw: &str, node: Uuid) -> Option<String> {
    let (scheme, rest) = raw.split_once("://")?;
    let authority = rest.strip_suffix("/x-driver/v1")?;
    if !scheme.eq_ignore_ascii_case("wss") {
        return None;
    }
    let port = if let Some(bracketed) = authority.strip_prefix('[') {
        let (host, suffix) = bracketed.split_once(']')?;
        host.parse::<Ipv6Addr>().ok()?;
        suffix
    } else {
        let end = authority.find(':').unwrap_or(authority.len());
        let (host, suffix) = authority.split_at(end);
        if host.is_empty()
            || !host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._~-".contains(&b))
        {
            return None;
        }
        let last = host.trim_end_matches('.').rsplit('.').next()?;
        if !last.is_empty() && last.bytes().all(|b| b.is_ascii_digit()) {
            host.parse::<Ipv4Addr>().ok()?;
        }
        suffix
    };
    if !port.is_empty() {
        let digits = port.strip_prefix(':')?;
        if !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        digits.parse::<u16>().ok()?;
    }
    Some(format!("wss://{authority}/x-driver/v1?node_id={node}"))
}

fn trust(bundle: Option<String>) -> Result<Arc<ClientConfig>, &'static str> {
    let mut roots = RootCertStore::empty();
    if let Some(path) = bundle {
        const KEY: &str = "VIDEOIPATH_CA_BUNDLE";
        if !Path::new(&path).is_absolute() {
            return Err(KEY);
        }
        for cert in CertificateDer::pem_file_iter(path).map_err(|_| KEY)? {
            roots.add(cert.map_err(|_| KEY)?).map_err(|_| KEY)?;
        }
        if roots.is_empty() {
            return Err(KEY);
        }
    } else {
        roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
        if roots.is_empty() {
            return Err("system CA roots");
        }
    }
    let client =
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(|_| "TLS configuration")?
            .with_root_certificates(roots)
            .with_no_client_auth();
    Ok(Arc::new(client))
}

impl Config {
    pub fn load(get: impl Fn(&str) -> Option<String>) -> Result<Self, &'static str> {
        let host = get("VIDEOHUB_HOST")
            .filter(|h| !h.trim().is_empty())
            .ok_or("VIDEOHUB_HOST")?;
        let port = get("VIDEOHUB_PORT")
            .as_deref()
            .unwrap_or("9990")
            .parse::<u16>()
            .ok()
            .filter(|p| *p != 0)
            .ok_or("VIDEOHUB_PORT")?;
        let node = get("VIDEOIPATH_NODE_ID")
            .and_then(|s| s.parse::<Uuid>().ok())
            .filter(|u| !u.is_nil())
            .ok_or("VIDEOIPATH_NODE_ID")?;
        let level = match get("DRIVER_LOG_LEVEL").as_deref().unwrap_or("info") {
            "debug" => Level::Debug,
            "info" => Level::Info,
            "warning" => Level::Warning,
            "error" => Level::Error,
            _ => return Err("DRIVER_LOG_LEVEL"),
        };
        let url = get("VIDEOIPATH_URL")
            .and_then(|s| site_url(&s, node))
            .ok_or("VIDEOIPATH_URL")?;
        let mut request = url.into_client_request().map_err(|_| "VIDEOIPATH_URL")?;
        let token = get("VIDEOIPATH_TOKEN")
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_graphic()))
            .ok_or("VIDEOIPATH_TOKEN")?;
        let mut bearer =
            HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| "VIDEOIPATH_TOKEN")?;
        bearer.set_sensitive(true);
        request.headers_mut().insert("Authorization", bearer);
        Ok(Self {
            host,
            port,
            node,
            request,
            level,
            tls: trust(get("VIDEOIPATH_CA_BUNDLE"))?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::collections::HashMap;

    #[test]
    fn declared_values_match_the_runtime_parser() {
        let decl: Value = serde_json::from_str(include_str!("../driver-config.json")).unwrap();
        let cases: Value =
            serde_json::from_str(include_str!("../tests/declared-values.json")).unwrap();
        for case in cases["cases"].as_array().unwrap() {
            let binding = decl["inputs"]
                .as_array()
                .unwrap()
                .iter()
                .find(|e| e["name"] == case["input"])
                .unwrap()["env"]
                .as_str()
                .unwrap();
            let mut env = HashMap::from([
                ("VIDEOIPATH_URL", "wss://localhost/x-driver/v1".to_string()),
                ("VIDEOIPATH_NODE_ID", Uuid::new_v4().to_string()),
                ("VIDEOIPATH_TOKEN", "synthetic".to_owned()),
                ("VIDEOHUB_HOST", "localhost".to_owned()),
            ]);
            env.insert(
                binding,
                case["value"]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| case["value"].to_string()),
            );
            assert_eq!(
                Config::load(|k| env.get(k).cloned()).is_ok(),
                case["parser"],
                "{binding}"
            );
        }
    }
    #[test]
    fn rejects_repaired_urls_and_untrusted_authorities() {
        for raw in [
            "wss://@host/x-driver/v1",
            "wss://host:65536/x-driver/v1",
            "wss://127.1/x-driver/v1",
            "wss://host/foo/../x-driver/v1",
            "wss://host/x-driver/v1#",
            "wss://[:::]/x-driver/v1",
        ] {
            assert!(site_url(raw, Uuid::nil()).is_none());
        }
    }
}
