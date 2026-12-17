//! Caddy as a source of domains: which domain of a host goes to which of its local ports, read
//! from its Caddyfile and the `*.caddy` files beside it. A container published on that port
//! gets the domain.
//!
//! The reading is a tolerant line parser, not Caddy's: a site is a block opened at the top
//! level by its addresses, and a `reverse_proxy` line anywhere inside it names the upstreams.

use super::found::Found;
use super::host::{self, Host};

/// Prints every Caddy file of the host, each ending in a newline; nothing when there is none.
const SCRIPT: &str =
    "for f in /etc/caddy/Caddyfile /etc/caddy/*/*.caddy; do cat \"$f\" 2>/dev/null; echo; done; true";

/// `line` without its comment: a `#` that starts a token begins one.
fn uncommented(line: &str) -> &str {
    let mut prev = ' ';
    for (i, c) in line.char_indices() {
        if c == '#' && prev.is_whitespace() {
            return &line[..i];
        }
        prev = c;
    }
    line
}

/// The hosts of a site's addresses (`https://a.org, b.org:443`): no scheme, no port, no path.
/// An address that is only a port (`:8080`) names no host.
fn addresses(head: &str) -> Vec<String> {
    head.split(|c: char| c == ',' || c.is_whitespace())
        .map(|a| {
            let a = a.strip_prefix("https://").unwrap_or(a);
            let a = a.strip_prefix("http://").unwrap_or(a);
            let a = a.split('/').next().unwrap_or("");
            a.rsplit_once(':').map_or(a, |(h, _)| h)
        })
        .filter(|a| !a.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The port of an upstream (`127.0.0.1:4121`, `localhost:8787`, `:4140`,
/// `http://127.0.0.1:3000`), or nothing for one that names none.
fn port(upstream: &str) -> Option<u16> {
    let u = upstream
        .split_once("://")
        .map_or(upstream, |(_, rest)| rest);
    let u = u.split('/').next().unwrap_or("");
    u.rsplit_once(':')?.1.parse().ok()
}

/// Each (domain, port) the Caddy files send to, in the order they say it.
fn parse(text: &str) -> Vec<(String, u16)> {
    let mut out: Vec<(String, u16)> = Vec::new();
    let (mut depth, mut site) = (0usize, Vec::new());
    for line in text.lines() {
        let line = uncommented(line).trim();
        // Only a line that is a lone `}` closes, and only a trailing `{` opens: a `{uri}`
        // inside a line is a placeholder.
        if line == "}" {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                site.clear();
            }
            continue;
        }
        let opens = line.ends_with('{');
        let body = line.trim_end_matches('{').trim();
        if depth == 0 && opens {
            // `{` alone is the global options; `(name) {` is a snippet.
            site = match body.starts_with('(') {
                true => Vec::new(),
                false => addresses(body),
            };
        } else if depth > 0 {
            let mut words = body.split_whitespace();
            if words.next() == Some("reverse_proxy") {
                for port in words.filter_map(port) {
                    for domain in &site {
                        if !out.iter().any(|(d, p)| d == domain && *p == port) {
                            out.push((domain.clone(), port));
                        }
                    }
                }
            }
        }
        if opens {
            depth += 1;
        }
    }
    out
}

/// Each (domain, local port) Caddy on `host` sends to; nothing when it has no Caddy, when it
/// cannot be reached or when `hosts.toml` says `caddy = false`.
pub(crate) async fn sites(host: &Host) -> Vec<(String, u16)> {
    if host.caddy == Some(false) {
        return Vec::new();
    }
    match host::run(host, SCRIPT, b"").await {
        Ok(text) => parse(&text),
        Err(_) => Vec::new(),
    }
}

/// The host port a container's port mapping is published on (`127.0.0.1:4121->8000/tcp`).
fn published(mapping: &str) -> Option<u16> {
    let (outside, _) = mapping.split_once("->")?;
    outside.rsplit_once(':')?.1.parse().ok()
}

/// Gives each Docker app on `host_name` the domains Caddy sends to a port it is published on.
pub(crate) fn apply(found: &mut [Found], host_name: &str, sites: &[(String, u16)]) {
    for f in found
        .iter_mut()
        .filter(|f| f.kind == "docker" && f.host == host_name)
    {
        let ports: Vec<u16> = f.ports.iter().filter_map(|m| published(m)).collect();
        for (domain, port) in sites {
            if ports.contains(port) && !f.domains.contains(domain) {
                f.domains.push(domain.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CADDYFILE: &str = "{
\tservers {
\t\ttimeouts {
\t\t\tread_header 10s
\t\t}
\t}
}
femme.exposureai.org {
\tencode zstd gzip
\t# comment
\thandle_path /ios-x/* {
\t\trewrite * /ios{uri}
\t\treverse_proxy 127.0.0.1:8791
\t}
\treverse_proxy 127.0.0.1:8787
}
import /etc/caddy/wilo/*.caddy
flume-wilo.exposureai.org {
\ttls internal
\thandle @first {
\t\troot * /srv/wilo/splash
\t\tfile_server
\t}
\thandle {
\t\treverse_proxy 127.0.0.1:4121
\t}
}
wilo.exposureai.org {
\troot * /srv/wilo/sites/_index
\tfile_server
}
";

    #[test]
    fn each_site_is_read_with_the_ports_it_proxies_to() {
        let pairs = |v: &[(&str, u16)]| -> Vec<(String, u16)> {
            v.iter().map(|(d, p)| (d.to_string(), *p)).collect()
        };
        assert_eq!(
            parse(CADDYFILE),
            pairs(&[
                ("femme.exposureai.org", 8791),
                ("femme.exposureai.org", 8787),
                ("flume-wilo.exposureai.org", 4121),
            ])
        );
        // Snippets, the global block and a port-only address give nothing; schemes, ports and
        // a trailing comment are stripped; every upstream counts.
        let more = "(common) {\n\treverse_proxy :9000\n}\n{\n\treverse_proxy :9001\n}\n\
                    :8080 {\n\treverse_proxy :9002\n}\n\
                    https://a.example.org, b.example.org:443 { # two names\n\
                    \treverse_proxy localhost:8001 :8002 http://127.0.0.1:8003 # three\n}\n";
        assert_eq!(
            parse(more),
            pairs(&[
                ("a.example.org", 8001),
                ("b.example.org", 8001),
                ("a.example.org", 8002),
                ("b.example.org", 8002),
                ("a.example.org", 8003),
                ("b.example.org", 8003),
            ])
        );
        assert!(parse("").is_empty());
    }

    #[test]
    fn a_container_published_on_a_proxied_port_gets_the_domain() {
        let docker = |name: &str, host: &str, ports: &[&str]| Found {
            kind: "docker".to_owned(),
            host: host.to_owned(),
            name: name.to_owned(),
            ports: ports.iter().map(|p| p.to_string()).collect(),
            ..Found::default()
        };
        let mut found = vec![
            docker("wilo-flume", "darkosxl", &["127.0.0.1:4121->8000/tcp"]),
            docker("web", "darkosxl", &["0.0.0.0:80->8080/tcp", "8443/tcp"]),
            docker("elsewhere", "agentbox", &["127.0.0.1:4121->8000/tcp"]),
            Found {
                kind: "systemd".to_owned(),
                ..docker("unit", "darkosxl", &["127.0.0.1:4121->8000/tcp"])
            },
        ];
        found[1].domains.push("www.example.org".to_owned());
        let sites = [
            ("flume-wilo.exposureai.org".to_owned(), 4121),
            ("www.example.org".to_owned(), 80),
            ("example.org".to_owned(), 80),
            ("nobody.example.org".to_owned(), 8080),
        ];
        apply(&mut found, "darkosxl", &sites);
        assert_eq!(found[0].domains, vec!["flume-wilo.exposureai.org"]);
        assert_eq!(found[1].domains, vec!["www.example.org", "example.org"]);
        assert!(found[2].domains.is_empty() && found[3].domains.is_empty());
        assert_eq!(published("[::]:80->8080/tcp"), Some(80));
        assert_eq!(published("8443/tcp"), None);
    }
}
