//! Deleting an app, for good.
//!
//! Only the user does it, on their own desktop or phone, after typing a sentence with the
//! app's name: no `femmed` command and no tool deletes. What goes is a Dokploy app (its
//! service, its domains and its record; its volumes only when asked), the containers of a
//! Docker app, or a machine (its spot request first, or AWS starts it again). A systemd
//! service is not deleted from here, and neither is a machine that carries apps or the one
//! FEMME runs on. The manifest moves to `_deleted/` and the app's variables stay sealed for
//! 30 days, so a wrong delete can be rebuilt by hand.

use super::act::{self, Who};
use super::dokploy;
use super::found::Found;
use super::host::{self, Host, Hosts};
use super::manifest::Manifest;
use serde_json::{json, Value};
use std::path::Path;

/// What the user types to delete the app.
pub(super) fn sentence(id: &str, f: &Found) -> String {
    if f.domains.is_empty() {
        format!("delete {id} for good")
    } else {
        format!("delete {id} and its domains for good")
    }
}

/// What deleting the app takes with it, for the sheet that asks; nothing when FEMME does not
/// delete an app of this kind. `own` is the machine FEMME runs on.
pub(super) fn offer(hosts: &Hosts, m: &Manifest, f: &Found, own: Option<&str>) -> Option<Value> {
    let name = &m.source.name;
    let (what, volumes) = match m.source.kind.as_str() {
        "dokploy" => {
            let mut what = vec![format!("the service {name}")];
            match f.domains.len() {
                0 => {}
                1 => what.push("its domain".to_owned()),
                n => what.push(format!("its {n} domains")),
            }
            what.push("its record in Dokploy".to_owned());
            (what, true)
        }
        "docker" => {
            let what = format!("the containers of {name} on {}", m.source.host);
            (vec![what], true)
        }
        "aws-ec2" => {
            if own == Some(f.machine_id.as_str()) || act::carries(hosts, f) {
                return None;
            }
            let machine = format!("the machine {name} ({})", f.machine_id);
            let disks = "its disks that are set to go with it; the others stay".to_owned();
            (vec![machine, disks], false)
        }
        _ => return None,
    };
    Some(json!({"sentence": sentence(&m.id, f), "what": what, "volumes": volumes}))
}

/// The line that ends a machine: its spot request first, if it has one.
fn terminate(region: &str, id: &str) -> String {
    let aws = format!("AWS_PAGER= aws ec2 --region {region} --output text");
    format!(
        "set -e; r=$({aws} describe-instances --instance-ids {id} \
         --query 'Reservations[0].Instances[0].SpotInstanceRequestId'); \
         case \"$r\" in sir-*) {aws} cancel-spot-instance-requests \
         --spot-instance-request-ids \"$r\" >/dev/null;; esac; \
         {aws} terminate-instances --instance-ids {id} >/dev/null"
    )
}

/// Deletes the app where it runs, and says what was done. An error says with which status.
#[allow(clippy::too_many_arguments)]
pub(super) async fn remove(
    hosts: &Hosts,
    state: &Path,
    m: &Manifest,
    f: &Found,
    who: &Who,
    confirm: &str,
    volumes: bool,
) -> Result<String, (u16, String)> {
    if !who.is_device() {
        let why = "an app is deleted only by the user, on the desktop or the phone";
        return Err((403, why.to_owned()));
    }
    let own = act::own_machine();
    if offer(hosts, m, f, own.as_deref()).is_none() {
        let why = format!("FEMME does not delete {}: stop it instead", m.id);
        return Err((400, why));
    }
    let wanted = sentence(&m.id, f);
    if confirm != wanted {
        return Err((400, format!("type the sentence as it is: {wanted}")));
    }
    let bad = |why: String| (502, why);
    let name = &m.source.name;
    let host_of = || {
        let host = hosts.host.get(&m.source.host);
        host.ok_or((400, format!("hosts.toml does not name {:?}", m.source.host)))
    };
    let mut done = format!("deleted {}", m.id);
    match m.source.kind.as_str() {
        "dokploy" => {
            let host = host_of()?;
            let key = crate::keys::get(state, &host.dokploy_key).ok().flatten();
            let key = key.ok_or((400, format!("no key {:?} in the vault", host.dokploy_key)))?;
            // An application's volumes are Docker's: the panel leaves them, so they are named
            // before it forgets the app.
            let named = match volumes && !f.compose {
                true => dokploy::volumes(&dokploy::one(host, &key, f).await.map_err(bad)?),
                false => Vec::new(),
            };
            dokploy::delete(host, &key, f, volumes).await.map_err(bad)?;
            let named: Vec<&str> = named.iter().map(String::as_str).collect();
            if let Some(line) = volumes_line(&named) {
                match host::run(host, &line, b"").await {
                    Ok(_) => done.push_str(&format!(" and {} volumes", named.len())),
                    Err(why) => done.push_str(&format!("; its volumes are still there: {why}")),
                }
            }
        }
        "docker" => {
            if !act::plain(name) {
                return Err((400, format!("{name:?}: not a plain name")));
            }
            let containers = if volumes {
                "docker rm -f -v"
            } else {
                "docker rm -f"
            };
            let line = act::docker(name, &format!("docker service rm {name}"), containers);
            host::run(host_of()?, &line, b"").await.map_err(bad)?;
        }
        _ => {
            let region = m.source.host.strip_prefix("aws:").unwrap_or("");
            if !act::plain(region) || !act::plain(&f.machine_id) {
                let why = format!("{}: its region or its id is not known", m.id);
                return Err((400, why));
            }
            let line = terminate(region, &f.machine_id);
            host::run(&Host::default(), &line, b"").await.map_err(bad)?;
        }
    }
    Ok(done)
}

/// The line that removes these Docker volumes, once the service that held them is gone.
fn volumes_line(names: &[&str]) -> Option<String> {
    let plain: Vec<&str> = names.iter().copied().filter(|n| act::plain(n)).collect();
    // The service's containers take a moment to go, and a volume in use is not removed.
    (!plain.is_empty()).then(|| {
        format!(
            "for i in 1 2 3 4 5 6; do docker volume rm {0} >/dev/null 2>&1 && exit 0; sleep 5; \
             done; docker volume rm {0}",
            plain.join(" ")
        )
    })
}

/// Puts a deleted app's manifest aside, in `_deleted/`.
pub(super) fn set_aside(dir: &Path, id: &str) -> std::io::Result<()> {
    let from = dir.join(format!("{id}.toml"));
    if !from.exists() {
        return Ok(());
    }
    std::fs::create_dir_all(dir.join("_deleted"))?;
    std::fs::rename(from, dir.join("_deleted").join(format!("{id}.toml")))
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
            kind: kind.to_owned(),
            host: host.to_owned(),
            name: name.to_owned(),
            machine_id: "i-0abc".to_owned(),
            ..Found::default()
        };
        (m, f)
    }

    fn hosts() -> Hosts {
        toml::from_str("[host.prod]\nssh = \"prod\"\n").unwrap()
    }

    #[test]
    fn the_sentence_names_the_app_and_says_when_domains_go_with_it() {
        let (_, mut f) = app("dokploy", "prod", "shop");
        assert_eq!(sentence("shop", &f), "delete shop for good");
        f.domains = vec!["shop.example".to_owned()];
        assert_eq!(sentence("shop", &f), "delete shop and its domains for good");
    }

    #[test]
    fn a_service_a_host_and_femmes_own_machine_are_not_offered() {
        let (m, f) = app("systemd", "prod", "caddy");
        assert!(offer(&hosts(), &m, &f, None).is_none());
        // A machine that carries apps, and the one FEMME runs on.
        let (m, f) = app("aws-ec2", "aws:eu-north-1", "prod");
        assert!(offer(&hosts(), &m, &f, None).is_none());
        let (m, f) = app("aws-ec2", "aws:eu-north-1", "bench");
        assert!(offer(&hosts(), &m, &f, Some("i-0abc")).is_none());
        let got = offer(&hosts(), &m, &f, Some("i-0other")).unwrap();
        assert_eq!(got["sentence"], "delete bench for good");
        assert_eq!(got["volumes"], false);
        let (m, mut f) = app("dokploy", "prod", "shop");
        f.domains = vec!["a.example".to_owned(), "b.example".to_owned()];
        let got = offer(&hosts(), &m, &f, None).unwrap();
        let what = json!(["the service shop", "its 2 domains", "its record in Dokploy"]);
        assert_eq!((&got["what"], &got["volumes"]), (&what, &json!(true)));
    }

    #[tokio::test]
    async fn only_a_device_deletes_and_only_with_the_sentence_typed() {
        let (m, f) = app("docker", "prod", "thing");
        let state = std::env::temp_dir();
        let agent = Who::Local("chat 01ABC".to_owned());
        let right = "delete thing for good";
        let got = remove(&hosts(), &state, &m, &f, &agent, right, false).await;
        assert_eq!(got.unwrap_err().0, 403);
        let desk = Who::Device("desk".to_owned());
        let got = remove(&hosts(), &state, &m, &f, &desk, "delete thing", false).await;
        let (status, why) = got.unwrap_err();
        assert_eq!(status, 400);
        assert!(why.ends_with(right), "{why}");
    }

    #[test]
    fn a_machine_loses_its_spot_request_before_it_is_ended() {
        let line = terminate("eu-north-1", "i-0abc");
        let cancel = line.find("cancel-spot-instance-requests").unwrap();
        assert!(cancel < line.find("terminate-instances").unwrap());
        assert!(volumes_line(&["data", "bad name"])
            .unwrap()
            .ends_with("docker volume rm data"));
        assert!(volumes_line(&[]).is_none());
    }
}
