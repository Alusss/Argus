//! Best-effort public IP and region detection for install-time quota setup.

use std::time::Duration;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GeoInfo {
    pub public_ip: String,
    pub country: String,
    pub region: String,
    pub city: String,
    pub source: String,
}

impl GeoInfo {
    /// Aliyun CDT free monthly egress: 20 GB mainland China, 200 GB overseas
    /// (including Hong Kong, Macao and Taiwan). Unknown country means unknown.
    pub fn free_quota_gb(&self) -> Option<f64> {
        match self.country.as_str() {
            "CN" => Some(20.0),
            "" => None,
            _ => Some(200.0),
        }
    }

    pub fn is_mainland_china(&self) -> bool {
        self.country == "CN"
    }
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(2)))
        .http_status_as_error(false)
        .build()
        .new_agent()
}

fn get_text(url: &str) -> Option<String> {
    let mut response = agent().get(url).call().ok()?;
    if !(200..300).contains(&response.status().as_u16()) {
        return None;
    }
    response.body_mut().read_to_string().ok()
}

fn country_code(value: &str) -> String {
    let value = value.trim();
    if value.len() == 2
        && value.chars().all(|c| c.is_ascii_alphabetic())
        && !value.eq_ignore_ascii_case("xx")
    {
        value.to_ascii_uppercase()
    } else {
        String::new()
    }
}

fn from_ipinfo(text: &str) -> Option<GeoInfo> {
    #[derive(Deserialize)]
    struct IpInfo {
        #[serde(default)]
        ip: String,
        #[serde(default)]
        country: String,
        #[serde(default)]
        region: String,
        #[serde(default)]
        city: String,
    }
    let value: IpInfo = serde_json::from_str(text).ok()?;
    let country = country_code(&value.country);
    let public_ip = value.ip.trim().to_string();
    if country.is_empty() {
        return None;
    }
    Some(GeoInfo {
        public_ip,
        country,
        region: value.region.trim().to_string(),
        city: value.city.trim().to_string(),
        source: "ipinfo.io".to_string(),
    })
}

fn from_cloudflare(text: &str) -> Option<GeoInfo> {
    let mut ip = String::new();
    let mut country = String::new();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key.trim() {
            "ip" => ip = value.trim().to_string(),
            "loc" => country = country_code(value),
            _ => {}
        }
    }
    if country.is_empty() {
        return None;
    }
    Some(GeoInfo {
        public_ip: ip,
        country,
        region: String::new(),
        city: String::new(),
        source: "cloudflare.com/cdn-cgi/trace".to_string(),
    })
}

type SourceParser = fn(&str) -> Option<GeoInfo>;

fn from_identme(text: &str) -> Option<GeoInfo> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let string = |key: &str| {
        value
            .get(key)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string()
    };
    let public_ip = string("ip");
    let country = country_code(&string("country"));
    if country.is_empty() {
        return None;
    }
    Some(GeoInfo {
        public_ip,
        country,
        region: string("region"),
        city: string("city"),
        source: "ident.me".to_string(),
    })
}

/// Try the primary source first, then independent fallbacks. Any network,
/// status, JSON or validation failure discards that source; the installer
/// never blocks on this function.
pub fn detect() -> Option<GeoInfo> {
    const SOURCES: [(&str, SourceParser); 3] = [
        ("https://ipinfo.io/json", from_ipinfo),
        ("https://www.cloudflare.com/cdn-cgi/trace", from_cloudflare),
        ("https://ident.me/json", from_identme),
    ];
    for (url, parser) in SOURCES {
        if let Some(text) = get_text(url) {
            if let Some(info) = parser(&text) {
                return Some(info);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ipinfo() {
        let info = from_ipinfo(
            r#"{"ip":"203.0.113.7","city":"Shanghai","region":"Shanghai","country":"CN"}"#,
        )
        .unwrap();
        assert_eq!(info.country, "CN");
        assert_eq!(info.city, "Shanghai");
        assert_eq!(info.free_quota_gb(), Some(20.0));
    }

    #[test]
    fn parses_cloudflare_trace_and_overseas_quota() {
        let info = from_cloudflare("ip=198.51.100.9\nloc=HK\n").unwrap();
        assert_eq!(info.public_ip, "198.51.100.9");
        assert_eq!(info.country, "HK");
        assert_eq!(info.free_quota_gb(), Some(200.0));
    }

    #[test]
    fn rejects_empty_or_invalid_sources() {
        assert!(from_ipinfo("{}").is_none());
        assert!(from_cloudflare("not a trace").is_none());
        assert!(from_identme("{}").is_none());
        assert!(from_cloudflare("ip=198.51.100.9\nloc=XX\n").is_none());
    }
}
