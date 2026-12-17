//! Acting on an app: deploy, redeploy, restart, stop, start.
//!
//! What an action is depends on where the app runs: Dokploy's API for its apps, `docker` for a
//! lone container, `systemctl` for a service, the EC2 API for a machine. Nobody is asked to
//! confirm (the user's choice: agents may act), with two exceptions that protect what carries
//! other apps: the machine FEMME itself runs on is never stopped from here, and a machine that
//! hosts other apps is stopped only by the user, from the desktop or the phone.

use super::dokploy;
use super::found::Found;
use super::host::{self, Host, Hosts};
use super::manifest::Manifest;

/// What can be done to an app.
pub(crate) const ACTIONS: [&str; 5] = ["deploy", "redeploy", "restart", "stop", "start"];

/// Who asks: the user on an enrolled desktop or phone, or anything on this machine (a
/// terminal, an agent's chat).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Who {
    Device(String),
    Local(String),
}

impl Who {
    /// Whoever runs `femmed` here: the chat it runs in, or a terminal.
    pub(crate) fn here() -> Who {
        match std::env::var("FEMME_SID") {
            Ok(sid) if !sid.is_empty() => Who::Local(format!("chat {sid}")),
            _ => Who::Local("a terminal".to_owned()),
        }
    }

    /// Whether it is the user on one of their own devices.
    pub(crate) fn is_device(&self) -> bool {
        matches!(self, Who::Device(_))
    }

    /// For the events: who did it.
    pub(crate) fn name(&self) -> &str {
        match self {
            Who::Device(name) | Who::Local(name) => name,
        }
    }
}

/// The actions an app of this kind has.
pub(crate) fn offered(kind: &str) -> &'static [&'static str] {
    match kind {
        "dokploy" => &ACTIONS,
        "docker" | "systemd" | "aws-ec2" => &ACTIONS[2..],
        _ => &[],
    }
}

/// Whether a name can go in a command as it is.
pub(super) fn plain(name: &str) -> bool {
    let ok = |c: char| c.is_ascii_alphanumeric() || "._-@:".contains(c);
    !name.is_empty() && name.chars().all(ok) && !name.starts_with('-')
}

/// The EC2 instance this process runs on, or nothing off EC2.
pub(super) fn own_machine() -> Option<String> {
    let id = std::fs::read_to_string("/sys/devices/virtual/dmi/id/board_asset_tag").ok()?;
    let id = id.trim();
    id.starts_with("i-").then(|| id.to_owned())
}

/// Whether the machine is one `hosts.toml` names: it carries apps.
pub(super) fn carries(hosts: &Hosts, f: &Found) -> bool {
    let named = |(name, host): (&String, &Host)| *name == f.name || host.ssh == f.name;
    hosts.host.iter().any(named)
}

/// A Docker app is a Swarm service, a compose project or one container. The line that runs
/// `service_does` when it is the first, and `containers_do` with the ids of its containers
/// when it is one of the others.
pub(super) fn docker(name: &str, service_does: &str, containers_do: &str) -> String {
    format!(
        "if docker service inspect {name} >/dev/null 2>&1; then {service_does}; else \
         ids=$(docker ps -aq --filter label=com.docker.compose.project={name}); \
         [ -n \"$ids\" ] || ids=$(docker ps -aq --filter name='^/{name}$'); \
         [ -n \"$ids\" ] || {{ echo 'no container of {name}' >&2; exit 1; }}; \
         {containers_do} $ids; fi"
    )
}

/// Why this machine may not be stopped or restarted by `who`, if it may not. `own` is the
/// instance FEMME runs on.
fn refused(hosts: &Hosts, f: &Found, own: Option<&str>, who: &Who) -> Option<String> {
    if own.is_some_and(|own| own == f.machine_id) {
        return Some(format!(
            "{} is the machine FEMME runs on: it is not stopped from FEMME",
            f.name
        ));
    }
    (carries(hosts, f) && !who.is_device()).then(|| {
        format!(
            "{} hosts other apps: only the user stops it, from the desktop or the phone",
            f.name
        )
    })
}

/// The command that does `action` to something that is not a Dokploy app, and the host it runs
/// on (`None`: this machine).
fn command(m: &Manifest, f: &Found, system: bool, action: &str) -> Result<String, String> {
    let name = &m.source.name;
    if !plain(name) {
        return Err(format!("{name:?}: not a plain name"));
    }
    let verb = match action {
        "restart" | "stop" | "start" => action,
        _ => {
            return Err(format!(
                "{action}: only a Dokploy app is deployed; {} can be restarted, stopped, started",
                m.id
            ))
        }
    };
    match m.source.kind.as_str() {
        "docker" => {
            let service = match verb {
                "restart" => format!("docker service update --force {name} >/dev/null"),
                "stop" => format!("docker service scale {name}=0 >/dev/null"),
                _ => format!("docker service scale {name}=1 >/dev/null"),
            };
            Ok(docker(name, &service, &format!("docker {verb}")))
        }
        "systemd" if system => Ok(format!("sudo -n systemctl {verb} {name}")),
        "systemd" => Ok(format!("systemctl --user {verb} {name}")),
        "aws-ec2" => {
            let region = m.source.host.strip_prefix("aws:").unwrap_or("");
            if !plain(region) || !plain(&f.machine_id) {
                return Err(format!("{}: its region or its id is not known", m.id));
            }
            let call = match verb {
                "restart" => "reboot-instances",
                "stop" => "stop-instances",
                _ => "start-instances",
            };
            Ok(format!(
                "AWS_PAGER= aws ec2 {call} --region {region} --instance-ids {} --output text",
                f.machine_id
            ))
        }
        other => Err(format!("FEMME cannot {action} a {other} app")),
    }
}

/// Does `action` to the app, and says what was done.
pub(crate) async fn act(
    hosts: &Hosts,
    state: &std::path::Path,
    m: &Manifest,
    f: &Found,
    action: &str,
    who: &Who,
) -> Result<String, String> {
    if !ACTIONS.contains(&action) {
        return Err(format!("{action}: not one of {}", ACTIONS.join(", ")));
    }
    if m.source.kind == "dokploy" {
        let host = hosts.host.get(&m.source.host);
        let host = host.ok_or(format!("hosts.toml does not name {:?}", m.source.host))?;
        let key = crate::keys::get(state, &host.dokploy_key)
            .ok()
            .flatten()
            .ok_or(format!("no key {:?} in the vault", host.dokploy_key))?;
        dokploy::act(host, &key, f, action).await?;
        return Ok(format!("asked Dokploy to {action} {}", m.id));
    }
    let here = Host::default();
    let (host, system) = if m.source.kind == "aws-ec2" {
        if matches!(action, "stop" | "restart") {
            if let Some(why) = refused(hosts, f, own_machine().as_deref(), who) {
                return Err(why);
            }
        }
        (&here, false)
    } else {
        let host = hosts.host.get(&m.source.host);
        let host = host.ok_or(format!("hosts.toml does not name {:?}", m.source.host))?;
        (host, host.system_units.contains(&m.source.name))
    };
    host::run(host, &command(m, f, system, action)?, b"").await?;
    Ok(format!("{action}: {}", m.id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(kind: &str, host: &str, name: &str) -> (Manifest, Found) {
        let mut m = Manifest {
            id: name.to_owned(),
            ..Manifest::default()
        };
        m.source.kind = kind.to_owned();
        m.source.host = host.to_owned();
        m.source.name = name.to_owned();
        let f = Found {
            name: name.to_owned(),
            machine_id: "i-0abc".to_owned(),
            ..Found::default()
        };
        (m, f)
    }

    #[test]
    fn each_kind_of_app_has_its_own_command() {
        let cmd = |kind: &str, host: &str, system: bool, action: &str| {
            let (m, f) = app(kind, host, "thing");
            command(&m, &f, system, action)
        };
        // A Swarm service is updated in place; a compose project's or a lone container's
        // containers are found, then restarted.
        let docker = cmd("docker", "box", false, "restart").unwrap();
        assert!(docker.starts_with(
            "if docker service inspect thing >/dev/null 2>&1; then docker service update --force thing"
        ));
        assert!(docker.contains("label=com.docker.compose.project=thing"));
        assert!(docker.ends_with("docker restart $ids; fi"), "{docker}");
        assert!(cmd("docker", "box", false, "stop")
            .unwrap()
            .contains("scale thing=0"));
        assert_eq!(offered("dokploy").len(), 5);
        assert_eq!(offered("docker"), ["restart", "stop", "start"]);
        assert!(offered("femme").is_empty());
        assert_eq!(
            cmd("systemd", "box", false, "stop").unwrap(),
            "systemctl --user stop thing"
        );
        assert_eq!(
            cmd("systemd", "box", true, "start").unwrap(),
            "sudo -n systemctl start thing"
        );
        assert_eq!(
            cmd("aws-ec2", "aws:eu-north-1", false, "stop").unwrap(),
            "AWS_PAGER= aws ec2 stop-instances --region eu-north-1 --instance-ids i-0abc --output text"
        );
        assert!(cmd("aws-ec2", "aws:eu-north-1", false, "restart")
            .unwrap()
            .contains("reboot-instances"));
        assert!(cmd("docker", "box", false, "deploy").is_err());
        assert!(cmd("bedrock", "", false, "stop").is_err());
        assert!(cmd("aws-ec2", "nowhere", false, "stop").is_err());
        let (mut m, f) = app("docker", "box", "x");
        m.source.name = "x; rm -rf /".to_owned();
        assert!(command(&m, &f, false, "stop").is_err());
    }

    #[test]
    fn femmes_own_machine_is_never_stopped_and_a_host_only_by_the_user() {
        let mut hosts = Hosts::default();
        hosts.host.insert("darkosxl".to_owned(), Host::default());
        let agent = Who::Local("chat 01ABC".to_owned());
        let user = Who::Device("desktop".to_owned());
        let (_, own) = app("aws-ec2", "aws:eu-central-1", "femme");
        assert!(refused(&hosts, &own, Some("i-0abc"), &user)
            .unwrap()
            .contains("FEMME runs on"));
        let (_, host) = app("aws-ec2", "aws:eu-north-1", "darkosxl");
        assert!(refused(&hosts, &host, Some("i-other"), &agent)
            .unwrap()
            .contains("only the user"));
        assert_eq!(refused(&hosts, &host, Some("i-other"), &user), None);
        let (_, bench) = app("aws-ec2", "aws:us-east-1", "bench");
        assert_eq!(refused(&hosts, &bench, Some("i-other"), &agent), None);
        assert_eq!(refused(&hosts, &bench, None, &agent), None);
        assert!(user.is_device() && !agent.is_device() && agent.name() == "chat 01ABC");
    }
}
