#!/usr/bin/env bash
# Is there a fresh nightly copy of the box's disk (docs/aws.md, Backups)? Prints one of
#   ok: ...        the newest completed copy is young enough
#   waiting: ...   no copy yet, but the policy was set up or mended less than 36 h ago: nothing proved, nothing told
#   fault: ...     the policy is on ERROR, or the newest completed copy is older than 36 h, or there is none
#   skipped: ...   not known: not on AWS, no policy, AWS does not answer or refuses. Never a fault.
# and, under a fault, AWS's own reason if there is one. That line names the account: it is for the
# owner, never for a GitHub issue. Only copies the policy made count, so one made by hand hides nothing.
set -u
max_h=36
skip() { echo "skipped: $1"; exit 0; }
imds() { curl -sf -m 3 "$@"; }
export AWS_MAX_ATTEMPTS=2
ask() { timeout 30 aws --region "$region" --cli-connect-timeout 5 --cli-read-timeout 15 --output json "$@" 2>/dev/null; }

command -v aws >/dev/null || skip "no aws command"
token=$(imds -X PUT -H 'X-aws-ec2-metadata-token-ttl-seconds: 60' http://169.254.169.254/latest/api/token) || skip "not on AWS"
region=$(imds -H "X-aws-ec2-metadata-token: $token" http://169.254.169.254/latest/meta-data/placement/region) || skip "no region"
# An EBS disk's serial is its volume id without the dash.
part=$(findmnt -no SOURCE /) && disk=$(lsblk -ndo PKNAME "$part") && serial=$(lsblk -ndo SERIAL "/dev/$disk") || skip "no disk serial"
case $serial in vol*) volume=vol-${serial#vol} ;; *) skip "/ is not on an EBS volume" ;; esac

list=$(ask dlm get-lifecycle-policies) || skip "AWS did not answer (policies)"
id=$(jq -er '.Policies | map(select(.Description == "femme nightly")) | .[0].PolicyId // ""' <<<"$list" 2>/dev/null) || skip "unreadable answer (policies)"
state='' reason='' changed=0
if [ -n "$id" ]; then
  policy=$(ask dlm get-lifecycle-policy --policy-id "$id") || skip "AWS did not answer (policy)"
  state=$(jq -er '.Policy.State' <<<"$policy" 2>/dev/null) || skip "unreadable answer (policy)"
  reason=$(jq -r '.Policy.StatusMessage // ""' <<<"$policy")
  # An empty date is no error for `date`: it is today's midnight.
  changed=$(jq -er '.Policy.DateModified' <<<"$policy" 2>/dev/null) && changed=$(date -d "$changed" +%s 2>/dev/null) || skip "unreadable date (policy)"
fi
[ "$state" != ERROR ] || { printf 'fault: the nightly snapshot policy is on ERROR\n%s\n' "$reason"; exit 0; }

snaps=$(ask ec2 describe-snapshots --owner-ids self --filters "Name=volume-id,Values=$volume" Name=status,Values=completed \
  Name=tag-key,Values=aws:dlm:lifecycle-policy-id) || skip "AWS did not answer (snapshots)"
newest=$(jq -er '.Snapshots | map(.StartTime) | max // ""' <<<"$snaps" 2>/dev/null) || skip "unreadable answer (snapshots)"
now=$(date +%s)
if [ -z "$newest" ]; then
  [ -n "$id" ] || skip "no nightly snapshot policy"
  [ $((now - changed)) -gt $((max_h * 3600)) ] || { echo "waiting: the first nightly copy is not due yet"; exit 0; }
  echo "fault: there is no completed nightly copy at all"; exit 0
fi
at=$(date -d "$newest" +%s 2>/dev/null) || skip "unreadable date (snapshots)"
age=$(((now - at) / 3600))
if [ $((now - at)) -gt $((max_h * 3600)) ]; then
  echo "fault: the newest completed nightly copy is $age h old (over $max_h h)"
else
  echo "ok: the newest nightly copy is $age h old"
fi
