use betterdiscord::addons::AddonId;
use betterdiscord::netpolicy::*;
use std::collections::HashMap;
use std::sync::Mutex;

/// Stable test ids per label (real ids come from the addon registry).
fn id(label: &str) -> AddonId {
    static IDS: Mutex<Option<HashMap<String, AddonId>>> = Mutex::new(None);
    IDS.lock().unwrap().get_or_insert_with(HashMap::new).entry(label.into()).or_insert_with(AddonId::generate).clone()
}
fn plugin(n: &str) -> Requester {
    Requester::Plugin(id(n))
}
fn theme(n: &str) -> Requester {
    Requester::Theme(id(n))
}
fn entry(r: Option<Requester>, d: Directive, src: &str, allow: bool) -> Entry {
    Entry { requester: r, directive: d, source: src.into(), allow }
}
fn allowed(p: &Policy, r: &Requester, d: Directive, url: &str) -> bool {
    matches!(p.check(r, d, url), Decision::Allow { .. })
}

#[test]
fn plugin_needs_its_own_grant() {
    let p = Policy {
        unlisted: Unlisted::Deny,
        entries: vec![entry(Some(plugin("weather")), Directive::Connect, "api.foo.com", true)],
    };
    assert!(allowed(&p, &plugin("weather"), Directive::Connect, "https://api.foo.com/v1/today"));
    assert!(!allowed(&p, &plugin("other"), Directive::Connect, "https://api.foo.com/v1/today"), "scoped to one plugin");
    assert!(!allowed(&p, &plugin("weather"), Directive::Img, "https://api.foo.com/a.png"), "directive matters");
    assert!(!allowed(&p, &plugin("weather"), Directive::Connect, "https://foo.com/"), "exact host");
    assert!(allowed(&p, &plugin("weather"), Directive::Connect, "wss://api.foo.com/socket"), "wss for connect-src");
}

#[test]
fn global_entries_and_deny_wins() {
    let p = Policy {
        unlisted: Unlisted::Ask,
        entries: vec![
            entry(None, Directive::Img, "*.imgur.com", true),
            entry(Some(theme("shady")), Directive::Img, "i.imgur.com", false),
        ],
    };
    assert!(allowed(&p, &theme("nice"), Directive::Img, "https://i.imgur.com/x.png"));
    assert!(allowed(&p, &plugin("any"), Directive::Img, "https://i.imgur.com/x.png"), "all addons");
    assert!(!allowed(&p, &theme("nice"), Directive::Img, "https://imgur.com/x.png"), "*. excludes apex");
    assert!(matches!(p.check(&theme("shady"), Directive::Img, "https://i.imgur.com/x.png"), Decision::Deny { .. }));
    assert_eq!(p.check(&theme("nice"), Directive::Img, "https://other.com/x.png"), Decision::Ask);
    assert_eq!(p.check(&Requester::Core, Directive::Img, "https://i.imgur.com/x.png"), Decision::Ask, "global entries don't cover BD core");
}

#[test]
fn ports_and_paths() {
    let p = Policy {
        unlisted: Unlisted::Deny,
        entries: vec![
            entry(None, Directive::Connect, "https://api.foo.com/v2/", true),
            entry(None, Directive::Connect, "https://up.foo.com:8443/hook", true),
        ],
    };
    let r = plugin("x");
    assert!(allowed(&p, &r, Directive::Connect, "https://api.foo.com/v2/items?q=1"));
    assert!(!allowed(&p, &r, Directive::Connect, "https://api.foo.com/v1/items"));
    assert!(!allowed(&p, &r, Directive::Connect, "https://api.foo.com:8443/v2/items"), "non-default port needs listing");
    assert!(allowed(&p, &r, Directive::Connect, "https://up.foo.com:8443/hook"));
    assert!(!allowed(&p, &r, Directive::Connect, "https://up.foo.com:8443/hook/extra"), "exact path");
}

#[test]
fn hard_rules_beat_any_entry() {
    let p = Policy { unlisted: Unlisted::Ask, entries: vec![entry(None, Directive::Connect, "*.foo.com", true)] };
    let r = plugin("x");
    for (url, why) in [
        ("http://api.foo.com/", "http"),
        ("ws://api.foo.com/", "ws"),
        ("https://user:pw@api.foo.com/", "credentials"),
        ("https://127.0.0.1/", "loopback"),
        ("https://192.168.1.1/", "private"),
        ("https://169.254.169.254/latest/meta-data", "link-local/metadata"),
        ("https://[::1]/", "ipv6 loopback"),
        ("https://localhost/", "localhost"),
        ("https://router.local/", ".local"),
        ("https://8.8.8.8/", "ip literal"),
        ("file:///etc/passwd", "file"),
        ("javascript:alert(1)", "javascript"),
    ] {
        assert!(matches!(p.check(&r, Directive::Connect, url), Decision::Deny { .. }), "{why}: {url}");
    }
    assert!(allowed(&p, &r, Directive::Img, "data:image/png;base64,AAAA"), "data: images never touch the network");
    assert!(!allowed(&p, &r, Directive::Connect, "data:text/plain,hi"));
    assert!(is_private_ip("10.0.0.1".parse().unwrap()));
    assert!(is_private_ip("100.64.0.1".parse().unwrap()));
    assert!(is_private_ip("::ffff:127.0.0.1".parse().unwrap()));
    assert!(!is_private_ip("1.1.1.1".parse().unwrap()));
}

#[test]
fn csp_declarations() {
    let (ok, errs) = parse_csp(
        "img-src i.imgur.com *.githubusercontent.com; connect-src https://api.foo.com/v1/ wss://live.foo.com; \
         script-src evil.com; img-src * 'unsafe-inline' http://plain.com localhost 10.0.0.1",
    );
    let got: Vec<String> = ok.iter().map(|(d, s)| format!("{} {s}", d.name())).collect();
    assert_eq!(
        got,
        ["img-src i.imgur.com", "img-src *.githubusercontent.com", "connect-src https://api.foo.com/v1/", "connect-src wss://live.foo.com"]
    );
    assert_eq!(errs.len(), 6, "{errs:?}");
    assert!(errs[0].contains("script-src"));
}

#[test]
fn policy_round_trips_as_json() {
    let p = Policy {
        unlisted: Unlisted::Deny,
        entries: vec![entry(Some(plugin("weather")), Directive::Connect, "api.foo.com", true)],
    };
    let json = serde_json::to_string(&p).unwrap();
    assert!(json.contains(r#""directive":"connect-src""#), "{json}");
    assert!(!json.contains("weather"), "names never stored as identity: {json}");
    let back: Policy = serde_json::from_str(&json).unwrap();
    assert_eq!(back.entries, p.entries);
}
