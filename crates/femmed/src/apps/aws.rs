//! EC2 as a source of apps: every machine of the account in the regions `hosts.toml` names,
//! running or stopped, asked with this machine's own `aws` command and its own credentials.
//!
//! A terminated machine is gone and is left out. A stopped one keeps the time it stopped, so it
//! still counts as in use for 30 days after.

use chrono::NaiveDateTime;
use serde_json::Value;

use super::found::Found;
use super::host::{self, Aws, Host};

/// Whether `region` can go into a script as it is (`eu-north-1`).
fn region_ok(region: &str) -> bool {
    !region.is_empty()
        && !region.starts_with('-')
        && region
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// The command that lists the machines of `region`. No pager, whatever the user set.
fn script(region: &str) -> String {
    format!("AWS_PAGER= aws ec2 describe-instances --region {region} --output json")
}

/// The time in a machine's `StateTransitionReason` (`User initiated (2026-12-01 19:20:11
/// GMT)`), RFC 3339, or empty when it holds none.
fn stopped_at(reason: &str) -> String {
    let inside = reason
        .split_once('(')
        .and_then(|(_, rest)| rest.split_once(')'))
        .map(|(t, _)| t.trim());
    inside
        .and_then(|t| t.strip_suffix(" GMT"))
        .and_then(|t| NaiveDateTime::parse_from_str(t, "%Y-%m-%d %H:%M:%S").ok())
        .map(|t| t.and_utc().to_rfc3339())
        .unwrap_or_default()
}

/// The machines in what `describe-instances` answered for `region`.
fn parse(json: &Value, region: &str) -> Vec<Found> {
    let empty = Vec::new();
    let mut out = Vec::new();
    for reservation in json["Reservations"].as_array().unwrap_or(&empty) {
        for m in reservation["Instances"].as_array().unwrap_or(&empty) {
            let s = |k: &str| m[k].as_str().unwrap_or("");
            let tag = |key: &str| {
                m["Tags"]
                    .as_array()
                    .unwrap_or(&empty)
                    .iter()
                    .find(|t| t["Key"].as_str() == Some(key))
                    .and_then(|t| t["Value"].as_str())
                    .unwrap_or("")
                    .to_owned()
            };
            let state = m["State"]["Name"].as_str().unwrap_or("");
            let id = s("InstanceId");
            if state == "terminated" || id.is_empty() {
                continue;
            }
            let name = match tag("Name") {
                n if n.is_empty() => id.to_owned(),
                n => n,
            };
            out.push(Found {
                kind: "aws-ec2".to_owned(),
                host: format!("aws:{region}"),
                label: name.clone(),
                name,
                machine_id: id.to_owned(),
                status: match state {
                    "running" => "up",
                    "pending" => "deploying",
                    "stopping" | "stopped" | "shutting-down" => "stopped",
                    _ => "unknown",
                }
                .to_owned(),
                created: s("LaunchTime").to_owned(),
                image: s("InstanceType").to_owned(),
                last_active: match state {
                    "running" => String::new(),
                    _ => stopped_at(s("StateTransitionReason")),
                },
                project: tag("purpose"),
                ..Found::default()
            });
        }
    }
    out
}

/// The machines of every region in `aws`, and one problem for each region that could not be
/// read (`aws eu-north-1: why`). The regions are asked at the same time.
pub(crate) async fn discover(aws: &Aws) -> (Vec<Found>, Vec<String>) {
    let jobs = aws.regions.iter().map(|region| async move {
        if !region_ok(region) {
            return Err(format!("aws {region:?}: not a region's name"));
        }
        let printed = host::run(&Host::default(), &script(region), b"")
            .await
            .map_err(|e| format!("aws {region}: {e}"))?;
        let json: Value =
            serde_json::from_str(&printed).map_err(|e| format!("aws {region}: not JSON: {e}"))?;
        Ok(parse(&json, region))
    });
    let (mut found, mut problems) = (Vec::new(), Vec::new());
    for got in futures::future::join_all(jobs).await {
        match got {
            Ok(machines) => found.extend(machines),
            Err(why) => problems.push(why),
        }
    }
    (found, problems)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_region_name_goes_into_the_script() {
        assert!(region_ok("eu-north-1"));
        assert!(!region_ok(""));
        assert!(!region_ok("eu-north-1; rm -rf ~"));
        assert!(!region_ok("EU-NORTH-1") && !region_ok("-h"));
        assert!(script("eu-north-1").contains("--region eu-north-1 "));
    }

    #[test]
    fn the_stop_time_is_read_from_the_transition_reason() {
        assert_eq!(
            stopped_at("User initiated (2026-12-01 19:20:11 GMT)"),
            "2026-12-01T19:20:11+00:00"
        );
        assert_eq!(stopped_at(""), "");
        assert_eq!(stopped_at("Server.SpotInstanceTermination"), "");
    }

    #[test]
    fn every_machine_but_a_terminated_one_is_found_with_its_state_and_times() {
        let answer = json!({"Reservations": [
            {"Instances": [{
                "InstanceId": "i-0abc123", "InstanceType": "t3.small",
                "LaunchTime": "2026-10-30T14:12:03+00:00", "State": {"Name": "running"},
                "StateTransitionReason": "",
                "Tags": [{"Key": "Name", "Value": "web-box"}, {"Key": "purpose", "Value": "site"}]
            }, {
                "InstanceId": "i-0def456", "InstanceType": "g5.xlarge",
                "LaunchTime": "2026-11-02T08:00:00+00:00", "State": {"Name": "stopped"},
                "StateTransitionReason": "User initiated (2026-12-01 19:20:11 GMT)"
            }]},
            {"Instances": [{
                "InstanceId": "i-0aaa789", "InstanceType": "t3.micro",
                "LaunchTime": "2026-09-01T00:00:00+00:00", "State": {"Name": "terminated"},
                "Tags": [{"Key": "Name", "Value": "gone"}]
            }, {
                "InstanceId": "i-0bbb000", "InstanceType": "t3.micro",
                "LaunchTime": "2026-12-17T08:00:00+00:00", "State": {"Name": "pending"}
            }]}
        ]});
        let found = parse(&answer, "eu-north-1");
        let names: Vec<&str> = found.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["web-box", "i-0def456", "i-0bbb000"]);
        let web = &found[0];
        assert_eq!(
            (
                web.kind.as_str(),
                web.host.as_str(),
                web.label.as_str(),
                web.machine_id.as_str()
            ),
            ("aws-ec2", "aws:eu-north-1", "web-box", "i-0abc123")
        );
        assert_eq!(
            (
                web.status.as_str(),
                web.image.as_str(),
                web.project.as_str()
            ),
            ("up", "t3.small", "site")
        );
        assert_eq!(
            (web.created.as_str(), web.last_active.as_str()),
            ("2026-10-30T14:12:03+00:00", "")
        );
        let stopped = &found[1];
        assert_eq!(
            (
                stopped.status.as_str(),
                stopped.last_active.as_str(),
                stopped.label.as_str()
            ),
            ("stopped", "2026-12-01T19:20:11+00:00", "i-0def456")
        );
        assert_eq!(found[2].status, "deploying");
        assert!(parse(&json!({}), "eu-north-1").is_empty());
    }
}
