//! URL checks for component properties and actions.

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{BuildHasher, RandomState};
use std::net::{Ipv4Addr, Ipv6Addr};

use icu_properties::{CodePointMapData, props::GeneralCategory};
use percent_encoding::percent_decode_str;
use thiserror::Error;

/// How a renderer uses a URL. The highest context takes precedence.
#[derive(
    Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash, serde::Deserialize, serde::Serialize,
)]
#[serde(rename_all = "lowercase")]
pub enum UrlContext {
    /// The renderer loads the resource automatically.
    Media,
    /// The user opens the resource.
    Navigation,
    /// The renderer embeds the resource.
    Embed,
}

use UrlContext::{Embed, Media, Navigation};

/// A configuration error in a URL policy.
#[derive(Debug, Error)]
pub enum PolicyError {
    /// The entry cannot identify a valid host.
    #[error("Invalid host or port in the URL allowlist")]
    Host,
    /// The value is not a media type.
    #[error("Invalid media type")]
    MediaType,
    /// Embedded resources require an absolute URL.
    #[error("Cannot allow relative URLs for embedded resources")]
    RelativeEmbed,
}

impl UrlContext {
    /// Marks a catalog property with the context for its URLs.
    pub fn mark(self, schema: &mut serde_json::Map<String, serde_json::Value>) {
        schema.insert("x-a2ui-url-context".into(), serde_json::json!(self));
    }
}

type Rewrite = dyn Fn(UrlContext, &str) -> Option<String> + Send + Sync;

/// A local warning for a blocked component property.
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UrlWarning<'a> {
    /// The local diagnostic code.
    pub code: &'static str,
    /// The surface that contains the component.
    pub surface_id: &'a str,
    /// The redacted URL.
    pub message: String,
}

type Warning = dyn Fn(UrlWarning<'_>) + Send + Sync;

/// A policy for all surfaces on one processor. The default permits all hosts.
#[derive(Default)]
pub struct UrlPolicy {
    hosts: Option<BTreeMap<UrlContext, Vec<Entry>>>,
    relative: BTreeSet<UrlContext>,
    http: BTreeSet<UrlContext>,
    types: BTreeSet<String>,
    rewrite: Option<Box<Rewrite>>,
    warning: Option<Box<Warning>>,
    warning_keys: RandomState,
}

impl UrlPolicy {
    /// Blocks hosts until you add them. Each context requires a separate list.
    #[must_use]
    pub fn allowlist() -> Self {
        Self {
            hosts: Some(BTreeMap::new()),
            ..Self::default()
        }
    }

    /// Adds a host, optionally with a port. A leading wildcard matches subdomains only.
    /// The first entry switches a permissive policy to an allowlist.
    ///
    /// # Errors
    /// Returns an error for an invalid host, port or wildcard.
    pub fn allow_host(&mut self, context: UrlContext, entry: &str) -> Result<(), PolicyError> {
        let wildcard = entry.starts_with("*.");
        let host = entry.strip_prefix("*.").unwrap_or(entry);
        let authority = Authority::parse(host, true).ok_or(PolicyError::Host)?;
        if wildcard
            && (!authority.name.contains('.')
                || authority.name.starts_with('[')
                || authority.name.parse::<Ipv4Addr>().is_ok())
        {
            return Err(PolicyError::Host);
        }
        self.hosts
            .get_or_insert_default()
            .entry(context)
            .or_default()
            .push(Entry {
                authority,
                wildcard,
            });
        Ok(())
    }

    /// Allows HTTP for listed hosts in this context.
    pub fn allow_http(&mut self, context: UrlContext) {
        self.http.insert(context);
    }

    /// Allows relative URLs for media or navigation.
    ///
    /// # Errors
    /// Returns an error for the embed context.
    pub fn allow_relative(&mut self, context: UrlContext) -> Result<(), PolicyError> {
        if context == Embed {
            return Err(PolicyError::RelativeEmbed);
        }
        self.relative.insert(context);
        Ok(())
    }

    /// Allows another media type in data URLs.
    ///
    /// # Errors
    /// Returns an error for an invalid type or subtype.
    pub fn allow_media_data_type(&mut self, value: &str) -> Result<(), PolicyError> {
        if !valid_type(value) {
            return Err(PolicyError::MediaType);
        }
        self.types.insert(value.to_ascii_lowercase());
        Ok(())
    }

    /// Sets the host check or rewrite. Return None to block the URL.
    /// The baseline checks the result again if the URL changes.
    pub fn set_rewrite(
        &mut self,
        rewrite: impl Fn(UrlContext, &str) -> Option<String> + Send + Sync + 'static,
    ) {
        self.rewrite = Some(Box::new(rewrite));
    }

    /// Receives local `URL_BLOCKED` warnings with the surface ID and redacted URL.
    /// A mounted property reports a blocked URL once until the input changes or the block ends.
    /// Each snapshot reports its own warnings.
    /// Treat the host and media type as untrusted text.
    pub fn on_warning(&mut self, handler: impl Fn(UrlWarning<'_>) + Send + Sync + 'static) {
        self.warning = Some(Box::new(handler));
    }

    /// Returns the permitted URL or None. The SDK preserves the original spelling.
    #[must_use]
    pub fn check(&self, context: UrlContext, input: &str) -> Option<String> {
        if !self.permits(context, input, true) {
            return None;
        }
        let Some(rewrite) = &self.rewrite else {
            return Some(input.to_owned());
        };
        let result =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| rewrite(context, input)))
                .ok()??;
        (result == input || self.permits(context, &result, false)).then_some(result)
    }

    pub(crate) fn has_warning_handler(&self) -> bool {
        self.warning.is_some()
    }

    pub(crate) fn property(
        &self,
        surface: &str,
        context: UrlContext,
        input: &str,
        path: &str,
        report: &mut dyn FnMut(u64) -> bool,
    ) -> Option<String> {
        let output = self.check(context, input);
        if output.is_none()
            && let Some(warn) = &self.warning
            // Keep only a key for each blocked input. The URL can contain private data.
            && report(self.warning_keys.hash_one((path, context, input)))
        {
            warn(UrlWarning {
                surface_id: surface,
                code: "URL_BLOCKED",
                message: redact(input),
            });
        }
        output
    }

    fn permits(&self, context: UrlContext, input: &str, check_hosts: bool) -> bool {
        if input.is_empty() || unsafe_text(input) || input.starts_with("//") {
            return false;
        }
        let Some((scheme, rest)) = scheme(input) else {
            return self.relative.contains(&context)
                || (context == Media && (!check_hosts || self.hosts.is_none()));
        };
        match scheme.as_str() {
            "https" | "http" => {
                let Some(host) = Authority::from_url(rest) else {
                    return false;
                };
                if !check_hosts {
                    return true;
                }
                let Some(hosts) = &self.hosts else {
                    return true;
                };
                (scheme == "https" || self.http.contains(&context))
                    && hosts.get(&context).is_some_and(|entries| {
                        entries
                            .iter()
                            .any(|entry| entry.matches(&host, default_port(&scheme)))
                    })
            }
            "mailto" | "tel" => context == Navigation,
            "data" if context == Media => media_type(rest).is_some_and(|kind| {
                self.types.contains(&kind)
                    || (kind != "image/svg+xml"
                        && ["image/", "audio/", "video/"]
                            .iter()
                            .any(|prefix| kind.starts_with(prefix)))
            }),
            _ => false,
        }
    }
}

fn unsafe_text(input: &str) -> bool {
    let category = CodePointMapData::<GeneralCategory>::new();
    input.chars().any(|c| {
        c == '\\'
            || c.is_control()
            || c.is_whitespace()
            || category.get(c) == GeneralCategory::Format
    })
}

fn scheme(input: &str) -> Option<(String, &str)> {
    let (name, rest) = input.split_once(':')?;
    (name.as_bytes().first()?.is_ascii_alphabetic()
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"+.-".contains(&c)))
    .then(|| (name.to_ascii_lowercase(), rest))
}

fn valid_type(input: &str) -> bool {
    input.split_once('/').is_some_and(|(a, b)| {
        [a, b].iter().all(|s| {
            !s.is_empty()
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"!$%&'*+-.^_\x60|~".contains(&c))
        })
    })
}

fn media_type(rest: &str) -> Option<String> {
    let (header, _) = rest.split_once(',')?;
    if header.contains('#') {
        return None;
    }
    let kind = header.split(';').next()?;
    valid_type(kind).then(|| kind.to_ascii_lowercase())
}

fn default_port(scheme: &str) -> u16 {
    if scheme == "https" { 443 } else { 80 }
}

struct Entry {
    authority: Authority,
    wildcard: bool,
}

impl Entry {
    fn matches(&self, host: &Authority, default: u16) -> bool {
        self.authority
            .port
            .is_none_or(|port| port == host.port.unwrap_or(default))
            && if self.wildcard {
                host.name
                    .strip_suffix(&self.authority.name)
                    .is_some_and(|s| s.ends_with('.'))
            } else {
                host.name == self.authority.name
            }
    }
}

struct Authority {
    name: String,
    port: Option<u16>,
}

impl Authority {
    fn from_url(rest: &str) -> Option<Self> {
        Self::parse(
            rest.strip_prefix("//")?.split(['/', '?', '#']).next()?,
            false,
        )
    }

    fn parse(input: &str, entry: bool) -> Option<Self> {
        let (raw, port) = match input.rsplit_once(':') {
            Some((host, port)) if !port.contains(']') => {
                if !port.bytes().all(|b| b.is_ascii_digit())
                    || (port.starts_with('0') && port.len() > 1)
                {
                    return None;
                }
                (host, Some(port.parse().ok()?))
            }
            _ => (input, None),
        };
        let name = if let Some(address) = raw.strip_prefix('[') {
            let address = address.strip_suffix(']')?.parse::<Ipv6Addr>().ok()?;
            url::Host::<String>::Ipv6(address).to_string()
        } else {
            if entry && (raw.contains(['%', '*']) || raw.ends_with('.')) {
                return None;
            }
            let decoded = percent_decode_str(raw).decode_utf8().ok()?;
            if !decoded.is_ascii()
                || unsafe_text(&decoded)
                || decoded.contains(['#', '%', '/', ':', '<', '>', '?', '@', '[', ']', '^', '|'])
            {
                return None;
            }
            let name = decoded
                .strip_suffix('.')
                .unwrap_or(&decoded)
                .to_ascii_lowercase();
            if name.split('.').any(str::is_empty) {
                return None;
            }
            let last = name.rsplit('.').next()?;
            if last.bytes().all(|b| b.is_ascii_digit())
                || last
                    .strip_prefix("0x")
                    .is_some_and(|s| s.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                name.parse::<Ipv4Addr>().ok()?;
            }
            name
        };
        Some(Self { name, port })
    }
}

/// Removes credentials, paths, query strings, fragments and data payloads.
#[must_use]
pub fn redact(input: &str) -> String {
    let Some((scheme, rest)) = scheme(input) else {
        return "relative".to_owned();
    };
    match scheme.as_str() {
        "http" | "https" if !unsafe_text(input) => {
            if let Some(host) = Authority::from_url(rest) {
                let mut out = format!("{scheme}://{}", host.name);
                if let Some(port) = host.port
                    && port != default_port(&scheme)
                {
                    out.push(':');
                    out.push_str(&port.to_string());
                }
                return out;
            }
        }
        "data" if !unsafe_text(input) => {
            if let Some(kind) = media_type(rest) {
                return format!("data:{kind}");
            }
        }
        "http" | "https" | "data" | "javascript" | "vbscript" | "file" | "blob" | "ftp"
        | "mailto" | "tel" => {}
        _ => return "other:".to_owned(),
    }
    format!("{scheme}:")
}
