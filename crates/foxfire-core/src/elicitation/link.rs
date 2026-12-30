use url::{Host, Url};

/// What a user should know about a link before opening it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinkCheck {
    pub host: Option<String>,
    pub warnings: Vec<&'static str>,
}

impl LinkCheck {
    pub fn new(url: &str) -> Self {
        let Ok(url) = Url::parse(url) else {
            return Self {
                host: None,
                warnings: vec!["URL could not be parsed. Verify it carefully before proceeding."],
            };
        };
        let host = url.host_str().map(str::to_owned);
        let local = match url.host() {
            Some(Host::Domain(domain)) => domain == "localhost",
            Some(Host::Ipv4(address)) => address.is_loopback(),
            Some(Host::Ipv6(address)) => address.is_loopback(),
            None => false,
        };
        let mut warnings = Vec::new();
        if !url.username().is_empty() || url.password().is_some() {
            warnings.push("URL contains embedded credentials. These may be visible to the server.");
        }
        if host.as_ref().is_some_and(|host| host.contains("xn--")) {
            warnings.push("URL contains punycode (internationalized domain). Verify the domain before proceeding.");
        }
        if url.scheme() != "https" && !(url.scheme() == "http" && local) {
            warnings.push("URL does not use HTTPS.");
        }
        Self { host, warnings }
    }
}
