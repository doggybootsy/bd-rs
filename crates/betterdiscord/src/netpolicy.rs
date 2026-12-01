//! Global network allowlist ("CSP for BetterDiscord").
//!
//! Every request BetterDiscord itself makes — theme images and fonts, plugin
//! HTTP/WebSocket requests, BD's own update checks — must pass [`Policy::check`].
//! Phoenix's own traffic is not affected. WASM plugins have no other way out
//! (no WASI, no sockets), so this is the single choke point.
//!
//! Model:
//! - Addons *declare* what they need in CSP syntax
//!   (`img-src https://i.imgur.com; connect-src https://api.example.com`), see
//!   [`parse_csp`]. Declaring is not granting.
//! - The user *grants* entries in one global list. Each entry is scoped to one
//!   addon (by its BD-assigned id; names are not identities) or to all addons,
//!   and can allow or deny (deny wins).
//! - Anything not granted is denied or asked about, per [`Unlisted`].
//!
//! Hard rules no entry can override: https/wss only, no credentials in URLs,
//! no loopback/private/link-local addresses (the fetcher must re-check the
//! resolved IP with [`is_private_ip`] to stop DNS rebinding), redirects are
//! re-checked hop by hop by the fetcher.

use crate::addons::AddonId;
use serde::{Deserialize, Serialize};
use std::net::IpAddr;
use url::{Host, Url};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Directive {
    #[serde(rename = "img-src")]
    Img,
    #[serde(rename = "font-src")]
    Font,
    #[serde(rename = "media-src")]
    Media,
    /// fetch / XHR-style requests and WebSockets
    #[serde(rename = "connect-src")]
    Connect,
}

impl Directive {
    pub fn from_name(n: &str) -> Option<Self> {
        Some(match n.to_ascii_lowercase().as_str() {
            "img-src" => Directive::Img,
            "font-src" => Directive::Font,
            "media-src" => Directive::Media,
            "connect-src" => Directive::Connect,
            _ => return None,
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            Directive::Img => "img-src",
            Directive::Font => "font-src",
            Directive::Media => "media-src",
            Directive::Connect => "connect-src",
        }
    }
}

/// Who is making the request. Addons are identified by their BD-assigned
/// [`AddonId`], never by their self-declared name (see [`crate::addons`]).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "lowercase")]
pub enum Requester {
    /// BetterDiscord itself (updater, addon store).
    Core,
    Theme(AddonId),
    Plugin(AddonId),
}

impl std::fmt::Display for Requester {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Requester::Core => write!(f, "BetterDiscord"),
            Requester::Theme(id) => write!(f, "theme {id}"),
            Requester::Plugin(id) => write!(f, "plugin {id}"),
        }
    }
}

/// A CSP-style source expression: `[https://|wss://]host[:port][/path]`.
/// `*.example.com` matches subdomains (not the apex). A path ending in `/`
/// is a prefix; otherwise it must match exactly. No port = the scheme's default.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    /// `None` = https (and wss for connect-src)
    pub scheme: Option<String>,
    pub host: String,
    pub port: Option<u16>,
    pub path: Option<String>,
}

impl Source {
    pub fn parse(expr: &str) -> Result<Source, String> {
        let e = expr.trim();
        if e.is_empty() || e == "*" || e.starts_with('\'') {
            return Err(format!("`{e}` is not allowed (name a host)"));
        }
        let (scheme, rest) = match e.split_once("://") {
            Some((s, r)) => {
                let s = s.to_ascii_lowercase();
                if s != "https" && s != "wss" {
                    return Err(format!("`{e}`: only https:// and wss:// are allowed"));
                }
                (Some(s), r)
            }
            None if e.ends_with(':') => return Err(format!("`{e}`: scheme-only sources are not allowed")),
            None => (None, e),
        };
        let (hostport, path) = match rest.find('/') {
            Some(i) => (&rest[..i], Some(rest[i..].to_owned())),
            None => (rest, None),
        };
        let (host, port) = match hostport.rsplit_once(':') {
            Some((h, p)) => (h, Some(p.parse::<u16>().map_err(|_| format!("`{e}`: bad port"))?)),
            None => (hostport, None),
        };
        let host = host.to_ascii_lowercase();
        let bare = host.strip_prefix("*.").unwrap_or(&host);
        if bare.is_empty()
            || bare.contains('*')
            || bare.contains('@')
            || !bare.contains('.')
            || bare.parse::<IpAddr>().is_ok()
            || bare.starts_with('[')
            || !bare.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
        {
            return Err(format!("`{e}`: host must be a domain like example.com or *.example.com"));
        }
        if is_local_name(bare) {
            return Err(format!("`{e}`: local hosts are never allowed"));
        }
        Ok(Source { scheme, host, port, path })
    }

    fn matches(&self, url: &Url, d: Directive) -> bool {
        let scheme = url.scheme();
        let scheme_ok = match &self.scheme {
            Some(s) => s == scheme,
            None => scheme == "https" || (scheme == "wss" && d == Directive::Connect),
        };
        let Some(Host::Domain(h)) = url.host() else { return false };
        let h = h.to_ascii_lowercase();
        let host_ok = match self.host.strip_prefix("*.") {
            Some(suffix) => h.ends_with(&format!(".{suffix}")),
            None => h == self.host,
        };
        let default_port = if scheme == "wss" || scheme == "https" { 443 } else { 0 };
        let port_ok = url.port_or_known_default() == Some(self.port.unwrap_or(default_port));
        let path_ok = match &self.path {
            None => true,
            Some(p) if p.ends_with('/') => url.path().starts_with(p.as_str()),
            Some(p) => url.path() == p,
        };
        scheme_ok && host_ok && port_ok && path_ok
    }
}

impl std::fmt::Display for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(s) = &self.scheme {
            write!(f, "{s}://")?;
        }
        write!(f, "{}", self.host)?;
        if let Some(p) = self.port {
            write!(f, ":{p}")?;
        }
        if let Some(p) = &self.path {
            write!(f, "{p}")?;
        }
        Ok(())
    }
}

/// Parse an addon's declared needs: `img-src a.com *.b.com; connect-src https://api.c.com`.
/// Returns what parsed plus one error per rejected token.
pub fn parse_csp(csp: &str) -> (Vec<(Directive, Source)>, Vec<String>) {
    let (mut ok, mut errs) = (vec![], vec![]);
    for part in csp.split(';').map(str::trim).filter(|p| !p.is_empty()) {
        let mut toks = part.split_whitespace();
        let name = toks.next().unwrap_or_default();
        let Some(d) = Directive::from_name(name) else {
            errs.push(format!("unknown directive `{name}`"));
            continue;
        };
        for t in toks {
            match Source::parse(t) {
                Ok(s) => ok.push((d, s)),
                Err(e) => errs.push(e),
            }
        }
    }
    (ok, errs)
}

/// One entry of the global list (persisted as `network-policy.json`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// `None` = applies to every addon (not to BD core unless stated).
    pub requester: Option<Requester>,
    pub directive: Directive,
    /// Source expression text, e.g. `*.imgur.com`.
    pub source: String,
    pub allow: bool,
}

/// What happens to a request no entry covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Unlisted {
    /// Ask the user (allow once / always for this addon / for all / never).
    #[default]
    Ask,
    Deny,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    Allow { entry: usize },
    Deny { reason: String },
    Ask,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Policy {
    #[serde(default)]
    pub unlisted: Unlisted,
    #[serde(default)]
    pub entries: Vec<Entry>,
}

fn is_local_name(host: &str) -> bool {
    let h = host.trim_end_matches('.');
    h == "localhost" || h.ends_with(".localhost") || h.ends_with(".local") || h.ends_with(".internal")
}

/// Loopback, private, link-local, CGNAT, unique-local, unspecified, multicast.
/// The fetcher must call this on the *resolved* address before connecting.
pub fn is_private_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            v.is_loopback()
                || v.is_private()
                || v.is_link_local()
                || v.is_unspecified()
                || v.is_broadcast()
                || v.is_multicast()
                || (o[0] == 100 && (64..128).contains(&o[1])) // CGNAT
                || o[0] == 0
        }
        IpAddr::V6(v) => {
            let s = v.segments();
            v.is_loopback()
                || v.is_unspecified()
                || v.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00 // unique local
                || (s[0] & 0xffc0) == 0xfe80 // link local
                || v.to_ipv4_mapped().is_some_and(|m| is_private_ip(IpAddr::V4(m)))
        }
    }
}

impl Policy {
    /// Decide whether `requester` may load `url` for `directive`.
    pub fn check(&self, requester: &Requester, directive: Directive, url: &str) -> Decision {
        let deny = |r: &str| Decision::Deny { reason: r.to_owned() };
        let Ok(u) = Url::parse(url) else { return deny("not a valid absolute URL") };
        match u.scheme() {
            "data" if directive != Directive::Connect => return Decision::Allow { entry: usize::MAX },
            "https" => {}
            "wss" if directive == Directive::Connect => {}
            s => return deny(&format!("{s}: is not allowed (https/wss only)")),
        }
        if !u.username().is_empty() || u.password().is_some() {
            return deny("credentials in URLs are not allowed");
        }
        match u.host() {
            Some(Host::Domain(d)) if is_local_name(&d.to_ascii_lowercase()) => return deny("local hosts are not allowed"),
            Some(Host::Domain(_)) => {}
            Some(Host::Ipv4(ip)) if is_private_ip(IpAddr::V4(ip)) => return deny("private addresses are not allowed"),
            Some(Host::Ipv6(ip)) if is_private_ip(IpAddr::V6(ip)) => return deny("private addresses are not allowed"),
            Some(_) => return deny("IP-address URLs need a hostname"),
            None => return deny("URL has no host"),
        }
        let applies = |e: &Entry| match &e.requester {
            Some(r) => r == requester,
            None => *requester != Requester::Core,
        };
        let mut allow = None;
        for (i, e) in self.entries.iter().enumerate() {
            if e.directive != directive || !applies(e) {
                continue;
            }
            let Ok(src) = Source::parse(&e.source) else { continue };
            if src.matches(&u, directive) {
                if !e.allow {
                    return deny(&format!("blocked by entry `{} {}`", e.directive.name(), e.source));
                }
                allow.get_or_insert(i);
            }
        }
        match (allow, self.unlisted) {
            (Some(entry), _) => Decision::Allow { entry },
            (None, Unlisted::Ask) => Decision::Ask,
            (None, Unlisted::Deny) => deny(&format!("{} is not allowlisted for {requester}", directive.name())),
        }
    }
}
