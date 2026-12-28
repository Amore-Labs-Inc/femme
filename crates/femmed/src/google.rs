//! `Req::Google`: the user's Gmail and Google Calendar through the daemon's own Google sign-in
//! (`docs/google.md`).
//!
//! The Google app is the user's: its client id and secret are in the key vault as
//! `GOOGLE_CLIENT_ID` and `GOOGLE_CLIENT_SECRET`. Sign-in is the installed-app flow with PKCE and
//! a loopback redirect the desktop listens on. Several accounts may be signed in: each one's
//! refresh token goes into the vault as `GOOGLE_REFRESH_<ADDRESS>` (`refresh_name`), and the
//! addresses into `<state>/google-accounts`, one a line. Access tokens live in memory only.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use femme_proto::rpc::{CalEvent, GoogleOp, GoogleResp, KeyOp, MailAct, MailHead, Rsvp};
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const ID: &str = "GOOGLE_CLIENT_ID";
const SECRET: &str = "GOOGLE_CLIENT_SECRET";
const ACCOUNTS: &str = "google-accounts";
const SCOPES: &str =
    "https://www.googleapis.com/auth/gmail.modify https://www.googleapis.com/auth/calendar";
const GMAIL: &str = "https://gmail.googleapis.com/gmail/v1/users/me";
const CAL: &str = "https://www.googleapis.com/calendar/v3";
/// How long a started sign-in waits for its browser.
const SIGN_IN_WAIT: Duration = Duration::from_secs(600);
const PAGE: usize = 25;

/// Sign-ins started and not finished: state → (PKCE verifier, redirect, when).
type Pending = HashMap<String, (String, String, Instant)>;
static PENDING: Mutex<Option<Pending>> = Mutex::new(None);
/// Each account's access token and when it stops working.
static TOKENS: Mutex<Option<HashMap<String, (String, Instant)>>> = Mutex::new(None);

type R<T> = Result<T, String>;

pub(crate) async fn handle(state: &Path, op: GoogleOp) -> R<GoogleResp> {
    let what = match &op {
        GoogleOp::SignIn { .. } => Some("sign-in"),
        GoogleOp::SignInUrl { .. } => Some("sign-in page"),
        GoogleOp::SignOut { .. } => Some("sign-out"),
        _ => None,
    };
    let r = run(state, op).await;
    match (&r, what) {
        (Ok(GoogleResp::Status { accounts, .. }), Some(w)) => {
            tracing::info!("google {w}: accounts now {}", accounts.join(", "))
        }
        (Err(e), Some(w)) => tracing::warn!("google {w} failed: {e}"),
        (Err(e), None) => tracing::warn!("google: {e}"),
        _ => {}
    }
    r
}

async fn run(state: &Path, op: GoogleOp) -> R<GoogleResp> {
    let dir = state.to_path_buf();
    match op {
        GoogleOp::Status => status(&dir),
        GoogleOp::SignInUrl { redirect } => sign_in_url(&dir, redirect),
        GoogleOp::SignIn { code, state } => sign_in(&dir, &code, &state).await,
        GoogleOp::SignOut { account } => {
            let _ = crate::keys::apply(
                &dir,
                KeyOp::Remove {
                    name: refresh_name(&account),
                },
            );
            let rest: Vec<String> = accounts(&dir)
                .into_iter()
                .filter(|a| *a != account)
                .collect();
            write_accounts(&dir, &rest)?;
            if let Some(t) = TOKENS.lock().unwrap().as_mut() {
                t.remove(&account);
            }
            status(&dir)
        }
        GoogleOp::Mails {
            account,
            query,
            page,
        } => mails(&dir, &account, &query, page).await,
        GoogleOp::Mail { account, id } => mail(&dir, &account, &id).await,
        GoogleOp::MailAct { account, id, act } => mail_act(&dir, &account, &id, act).await,
        GoogleOp::Send {
            account,
            to,
            subject,
            body,
            reply_to,
        } => send(&dir, &account, &to, &subject, &body, reply_to).await,
        GoogleOp::Events { from, to } => events(&dir, from, to).await,
        GoogleOp::Rsvp {
            account,
            calendar,
            event,
            answer,
        } => rsvp(&dir, &account, &calendar, &event, answer).await,
    }
}

fn key(dir: &Path, name: &str) -> R<Option<String>> {
    crate::keys::get(dir, name).map_err(|e| e.to_string())
}

/// The vault name of an account's refresh token: `GOOGLE_REFRESH_` and the address in capitals,
/// anything but a letter or digit as `_`.
fn refresh_name(account: &str) -> String {
    let tail: String = account
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    format!("GOOGLE_REFRESH_{tail}")
}

fn accounts(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join(ACCOUNTS))
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

fn write_accounts(dir: &Path, list: &[String]) -> R<()> {
    let text: String = list.iter().map(|a| format!("{a}\n")).collect();
    std::fs::write(dir.join(ACCOUNTS), text).map_err(|e| e.to_string())
}

fn status(dir: &Path) -> R<GoogleResp> {
    let configured = key(dir, ID)?.is_some() && key(dir, SECRET)?.is_some();
    let mut list = Vec::new();
    for a in accounts(dir) {
        if key(dir, &refresh_name(&a))?.is_some() {
            list.push(a);
        }
    }
    Ok(GoogleResp::Status {
        configured,
        accounts: list,
    })
}

fn client_pair(dir: &Path) -> R<(String, String)> {
    match (key(dir, ID)?, key(dir, SECRET)?) {
        (Some(id), Some(secret)) => Ok((id, secret)),
        _ => Err(format!(
            "the Google app is not set up: add {ID} and {SECRET} to the key vault (docs/google.md)"
        )),
    }
}

fn random(n: usize) -> R<String> {
    let mut b = vec![0u8; n];
    SystemRandom::new()
        .fill(&mut b)
        .map_err(|_| "no randomness".to_string())?;
    Ok(URL_SAFE_NO_PAD.encode(b))
}

/// Percent-encodes everything but the unreserved characters.
pub(crate) fn enc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn form(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| format!("{k}={}", enc(v)))
        .collect::<Vec<_>>()
        .join("&")
}

fn sign_in_url(dir: &Path, redirect: String) -> R<GoogleResp> {
    if !(redirect.starts_with("http://127.0.0.1:") || redirect.starts_with("http://localhost:")) {
        return Err("the redirect must be a loopback address".into());
    }
    let (id, _) = client_pair(dir)?;
    let (state, verifier) = (random(16)?, random(48)?);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let url = format!(
        "https://accounts.google.com/o/oauth2/v2/auth?{}",
        form(&[
            ("client_id", &id),
            ("redirect_uri", &redirect),
            ("response_type", "code"),
            ("scope", SCOPES),
            ("access_type", "offline"),
            // The chooser every time: else Google signs in the browser's account again, and
            // "add account" adds nothing.
            ("prompt", "select_account consent"),
            ("state", &state),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ])
    );
    let mut p = PENDING.lock().unwrap();
    let p = p.get_or_insert_with(HashMap::new);
    p.retain(|_, (_, _, at)| at.elapsed() < SIGN_IN_WAIT);
    p.insert(state, (verifier, redirect, Instant::now()));
    Ok(GoogleResp::SignInUrl { url })
}

fn http() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .expect("reqwest client")
}

/// The JSON of a response, or Google's error message.
async fn json_of(r: reqwest::Response) -> R<Value> {
    let status = r.status();
    let v: Value = r.json().await.unwrap_or(Value::Null);
    if status.is_success() {
        return Ok(v);
    }
    let why = v["error"]["message"]
        .as_str()
        .or(v["error_description"].as_str())
        .or(v["error"].as_str())
        .unwrap_or("no detail");
    Err(format!("Google answered {status}: {why}"))
}

async fn token_call(dir: &Path, extra: &[(&str, &str)]) -> R<Value> {
    let (id, secret) = client_pair(dir)?;
    let mut pairs = vec![
        ("client_id", id.as_str()),
        ("client_secret", secret.as_str()),
    ];
    pairs.extend_from_slice(extra);
    let r = http()
        .post("https://oauth2.googleapis.com/token")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(form(&pairs))
        .send()
        .await
        .map_err(|e| format!("Google sign-in: {e}"))?;
    json_of(r).await
}

fn remember(account: &str, v: &Value) {
    if let Some(t) = v["access_token"].as_str() {
        let life = v["expires_in"].as_u64().unwrap_or(3600).saturating_sub(60);
        let until = Instant::now() + Duration::from_secs(life);
        TOKENS
            .lock()
            .unwrap()
            .get_or_insert_with(HashMap::new)
            .insert(account.to_string(), (t.to_string(), until));
    }
}

async fn sign_in(dir: &Path, code: &str, state: &str) -> R<GoogleResp> {
    let (verifier, redirect, _) = PENDING
        .lock()
        .unwrap()
        .as_mut()
        .and_then(|p| p.remove(state))
        .ok_or("this sign-in expired or was not started here; start it again")?;
    let v = token_call(
        dir,
        &[
            ("code", code),
            ("code_verifier", &verifier),
            ("redirect_uri", &redirect),
            ("grant_type", "authorization_code"),
        ],
    )
    .await?;
    let refresh = v["refresh_token"]
        .as_str()
        .ok_or("Google sent no refresh token; remove FEMME's access in your Google account and sign in again")?;
    let access = v["access_token"]
        .as_str()
        .ok_or("Google sent no access token")?;
    let r = http()
        .get(format!("{GMAIL}/profile"))
        .bearer_auth(access)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let profile = json_of(r).await?;
    let account = profile["emailAddress"]
        .as_str()
        .filter(|a| !a.is_empty())
        .ok_or("Google did not say which account this is")?
        .to_string();
    remember(&account, &v);
    crate::keys::apply(
        dir,
        KeyOp::Put {
            name: refresh_name(&account),
            about: format!(
                "Google sign-in of {account} for FEMME's mail and calendar panels (the daemon uses it)"
            ),
            value: refresh.into(),
        },
    )?;
    let mut list = accounts(dir);
    if !list.contains(&account) {
        list.push(account);
        write_accounts(dir, &list)?;
    }
    status(dir)
}

async fn access(dir: &Path, account: &str) -> R<String> {
    let cached = TOKENS
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|t| t.get(account).cloned());
    if let Some((t, until)) = cached {
        if Instant::now() < until {
            return Ok(t);
        }
    }
    let refresh =
        key(dir, &refresh_name(account))?.ok_or_else(|| format!("{account} is not signed in"))?;
    let v = token_call(
        dir,
        &[("refresh_token", &refresh), ("grant_type", "refresh_token")],
    )
    .await?;
    remember(account, &v);
    v["access_token"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| "no access token".into())
}

async fn get(dir: &Path, account: &str, url: &str) -> R<Value> {
    let r = http()
        .get(url)
        .bearer_auth(access(dir, account).await?)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    json_of(r).await
}

async fn send_json(
    dir: &Path,
    account: &str,
    method: reqwest::Method,
    url: &str,
    body: &Value,
) -> R<Value> {
    let r = http()
        .request(method, url)
        .bearer_auth(access(dir, account).await?)
        .json(body)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    json_of(r).await
}

fn header<'a>(m: &'a Value, name: &str) -> &'a str {
    m["payload"]["headers"]
        .as_array()
        .and_then(|h| {
            h.iter().find(|h| {
                h["name"]
                    .as_str()
                    .is_some_and(|n| n.eq_ignore_ascii_case(name))
            })
        })
        .and_then(|h| h["value"].as_str())
        .unwrap_or("")
}

fn head_of(account: &str, m: &Value) -> MailHead {
    let labels: Vec<&str> = m["labelIds"]
        .as_array()
        .map(|l| l.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    MailHead {
        account: account.into(),
        id: m["id"].as_str().unwrap_or("").into(),
        thread: m["threadId"].as_str().unwrap_or("").into(),
        from: header(m, "From").into(),
        subject: header(m, "Subject").into(),
        snippet: html_unescape(m["snippet"].as_str().unwrap_or("")),
        date: m["internalDate"]
            .as_str()
            .and_then(|d| d.parse().ok())
            .unwrap_or(0),
        unread: labels.contains(&"UNREAD"),
        starred: labels.contains(&"STARRED"),
    }
}

async fn mails(dir: &Path, account: &str, query: &str, page: Option<String>) -> R<GoogleResp> {
    let q = if query.trim().is_empty() {
        "in:inbox"
    } else {
        query
    };
    let mut url = format!("{GMAIL}/messages?maxResults={PAGE}&q={}", enc(q));
    if let Some(p) = page {
        url.push_str(&format!("&pageToken={}", enc(&p)));
    }
    let list = get(dir, account, &url).await?;
    let ids: Vec<String> = list["messages"]
        .as_array()
        .map(|m| {
            m.iter()
                .filter_map(|m| m["id"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let heads = futures::future::join_all(ids.iter().map(|id| async move {
        let url = format!(
            "{GMAIL}/messages/{id}?format=metadata&metadataHeaders=From&metadataHeaders=Subject"
        );
        get(dir, account, &url).await
    }))
    .await;
    let mails = heads
        .into_iter()
        .filter_map(Result::ok)
        .map(|m| head_of(account, &m))
        .collect();
    Ok(GoogleResp::Mails {
        mails,
        next: list["nextPageToken"].as_str().map(str::to_string),
    })
}

fn b64_text(data: &str) -> String {
    URL_SAFE_NO_PAD
        .decode(data.trim_end_matches('='))
        .ok()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}

/// The first part of `mime` type in the tree under `p`.
fn part(p: &Value, mime: &str) -> Option<String> {
    if p["mimeType"].as_str() == Some(mime) {
        if let Some(d) = p["body"]["data"].as_str() {
            return Some(b64_text(d));
        }
    }
    p["parts"].as_array()?.iter().find_map(|c| part(c, mime))
}

/// HTML's character references: the named ones mail uses, and every numeric one (`&#160;`,
/// `&#x2019;`). An unknown one stays as it is.
fn html_unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let end = rest.find(';').filter(|e| *e <= 10);
        let ch = end.and_then(|e| {
            let name = &rest[1..e];
            let num = |n: &str, radix| u32::from_str_radix(n, radix).ok().and_then(char::from_u32);
            match name {
                _ if name.starts_with("#x") || name.starts_with("#X") => num(&name[2..], 16),
                _ if name.starts_with('#') => num(&name[1..], 10),
                "nbsp" => Some('\u{a0}'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "amp" => Some('&'),
                "middot" => Some('·'),
                "copy" => Some('©'),
                "reg" => Some('®'),
                "trade" => Some('™'),
                "hellip" => Some('…'),
                "mdash" => Some('—'),
                "ndash" => Some('–'),
                "lsquo" => Some('‘'),
                "rsquo" => Some('’'),
                "ldquo" => Some('“'),
                "rdquo" => Some('”'),
                "bull" => Some('•'),
                "euro" => Some('€'),
                "zwnj" | "zwj" | "shy" => Some('\u{200b}'),
                _ => None,
            }
        });
        match (ch, end) {
            (Some(c), Some(e)) => {
                // A non-breaking space reads as a space; zero-width marks are dropped.
                match c {
                    '\u{a0}' => out.push(' '),
                    '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{ad}' => {}
                    c => out.push(c),
                }
                rest = &rest[e + 1..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The `href` of an `<a ...>` tag's text (lowercased tag, original case kept from `raw`), when it
/// is a web address.
fn href_of(tag: &str, raw: &str) -> Option<String> {
    let at = tag.find("href=")? + 5;
    let v = &raw[at..];
    let (quote, v) = match v.chars().next()? {
        q @ ('"' | '\'') => (Some(q), &v[1..]),
        _ => (None, v),
    };
    let end = match quote {
        Some(q) => v.find(q)?,
        None => v.find([' ', '>']).unwrap_or(v.len()),
    };
    let url = html_unescape(&v[..end]);
    (url.starts_with("https://") || url.starts_with("http://")).then_some(url)
}

/// HTML reduced to its text. ponytail: drops tags, styles and scripts, keeps line breaks at
/// block ends, and a link's address after its words (`Download data <https://...>`) so the app can
/// open it; a real HTML-to-text crate if mails read badly.
fn html_text(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    // The open link's address and where its words began in `out`.
    let mut link: Option<(String, usize)> = None;
    while let Some(lt) = rest.find('<') {
        out.push_str(&rest[..lt]);
        let Some(gt) = rest[lt..].find('>') else {
            break;
        };
        let raw = &rest[lt + 1..lt + gt];
        let tag = raw.to_ascii_lowercase();
        rest = &rest[lt + gt + 1..];
        if tag == "a" || tag.starts_with("a ") || tag.starts_with("a\n") {
            link = href_of(&tag, raw).map(|u| (u, out.len()));
        } else if tag.trim() == "/a" {
            if let Some((url, from)) = link.take() {
                // The words were the address itself: it is not written twice.
                if html_unescape(out[from..].trim()) != url {
                    out.push_str(&format!(" <{url}>"));
                }
            }
        }
        for skip in ["style", "script", "head"] {
            if tag.starts_with(skip) {
                if let Some(end) = rest.to_ascii_lowercase().find(&format!("</{skip}")) {
                    rest = &rest[end..];
                }
            }
        }
        let name = tag
            .trim_start_matches('/')
            .split([' ', '/'])
            .next()
            .unwrap_or("");
        if matches!(
            name,
            "br" | "p" | "div" | "tr" | "li" | "h1" | "h2" | "h3" | "table"
        ) {
            out.push('\n');
        }
    }
    out.push_str(rest);
    let text = html_unescape(&out);
    let mut lines: Vec<&str> = text.lines().map(str::trim).collect();
    lines.dedup_by(|a, b| a.is_empty() && b.is_empty());
    lines.join("\n").trim().to_string()
}

async fn mail(dir: &Path, account: &str, id: &str) -> R<GoogleResp> {
    let m = get(
        dir,
        account,
        &format!("{GMAIL}/messages/{}?format=full", enc(id)),
    )
    .await?;
    let p = &m["payload"];
    let text = part(p, "text/plain")
        .or_else(|| part(p, "text/html").map(|h| html_text(&h)))
        .unwrap_or_default();
    Ok(GoogleResp::Mail {
        head: head_of(account, &m),
        to: header(&m, "To").into(),
        cc: header(&m, "Cc").into(),
        text,
    })
}

async fn mail_act(dir: &Path, account: &str, id: &str, act: MailAct) -> R<GoogleResp> {
    let url = format!("{GMAIL}/messages/{}", enc(id));
    let (add, remove): (&[&str], &[&str]) = match act {
        MailAct::Trash => {
            let trash = format!("{url}/trash");
            send_json(dir, account, reqwest::Method::POST, &trash, &json!({})).await?;
            return Ok(GoogleResp::Done);
        }
        MailAct::Archive => (&[], &["INBOX"]),
        MailAct::Read => (&[], &["UNREAD"]),
        MailAct::Unread => (&["UNREAD"], &[]),
        MailAct::Star => (&["STARRED"], &[]),
        MailAct::Unstar => (&[], &["STARRED"]),
    };
    let body = json!({ "addLabelIds": add, "removeLabelIds": remove });
    send_json(
        dir,
        account,
        reqwest::Method::POST,
        &format!("{url}/modify"),
        &body,
    )
    .await?;
    Ok(GoogleResp::Done)
}

/// A header value safe on one line: `=?UTF-8?B?..?=` when it is not plain ASCII.
fn header_value(s: &str) -> String {
    let s = s.replace(['\r', '\n'], " ");
    if s.is_ascii() {
        s
    } else {
        format!(
            "=?UTF-8?B?{}?=",
            base64::engine::general_purpose::STANDARD.encode(s)
        )
    }
}

async fn send(
    dir: &Path,
    account: &str,
    to: &str,
    subject: &str,
    body: &str,
    reply_to: Option<String>,
) -> R<GoogleResp> {
    let mut heads = vec![
        format!("To: {}", header_value(to)),
        format!("Subject: {}", header_value(subject)),
        "MIME-Version: 1.0".into(),
        "Content-Type: text/plain; charset=UTF-8".into(),
        "Content-Transfer-Encoding: 8bit".into(),
    ];
    let mut thread = None;
    if let Some(id) = reply_to {
        let url = format!(
            "{GMAIL}/messages/{}?format=metadata&metadataHeaders=Message-ID&metadataHeaders=References",
            enc(&id)
        );
        let m = get(dir, account, &url).await?;
        let msg_id = header(&m, "Message-ID");
        if !msg_id.is_empty() {
            let refs = header(&m, "References");
            heads.push(format!("In-Reply-To: {msg_id}"));
            heads.push(format!("References: {} {msg_id}", refs).trim().to_string());
        }
        thread = m["threadId"].as_str().map(str::to_string);
    }
    let raw = format!(
        "{}\r\n\r\n{}",
        heads.join("\r\n"),
        body.replace('\n', "\r\n")
    );
    let mut req = json!({ "raw": URL_SAFE_NO_PAD.encode(raw) });
    if let Some(t) = thread {
        req["threadId"] = json!(t);
    }
    let url = format!("{GMAIL}/messages/send");
    send_json(dir, account, reqwest::Method::POST, &url, &req).await?;
    Ok(GoogleResp::Done)
}

fn rfc3339(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .unwrap_or_default()
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// A start or end: `dateTime`, or an all-day `date` (midnight UTC of that day).
fn when(v: &Value) -> (i64, bool) {
    if let Some(t) = v["dateTime"].as_str() {
        let ms = chrono::DateTime::parse_from_rfc3339(t).map_or(0, |d| d.timestamp_millis());
        return (ms, false);
    }
    let ms = v["date"]
        .as_str()
        .and_then(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok())
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .map_or(0, |d| d.and_utc().timestamp_millis());
    (ms, true)
}

fn rsvp_of(s: &str) -> Option<Rsvp> {
    match s {
        "accepted" => Some(Rsvp::Yes),
        "declined" => Some(Rsvp::No),
        "tentative" => Some(Rsvp::Maybe),
        _ => None,
    }
}

fn event_of(account: &str, cal: &Value, e: &Value) -> Option<CalEvent> {
    if e["status"].as_str() == Some("cancelled") {
        return None;
    }
    let (start, all_day) = when(&e["start"]);
    let (end, _) = when(&e["end"]);
    let me = e["attendees"]
        .as_array()
        .and_then(|a| a.iter().find(|a| a["self"].as_bool() == Some(true)));
    let organizer_self = e["organizer"]["self"].as_bool() == Some(true);
    // An invitation not answered yet reads as Maybe: the panel then offers all three.
    let rsvp = me
        .filter(|_| !organizer_self)
        .map(|me| rsvp_of(me["responseStatus"].as_str().unwrap_or("")).unwrap_or(Rsvp::Maybe));
    let location = e["location"].as_str().unwrap_or("").to_string();
    let call = e["hangoutLink"]
        .as_str()
        .map(str::to_string)
        .or_else(|| {
            e["conferenceData"]["entryPoints"]
                .as_array()?
                .iter()
                .find_map(|p| {
                    (p["entryPointType"] == "video")
                        .then(|| p["uri"].as_str().map(str::to_string))?
                })
        })
        .or_else(|| {
            location
                .split_whitespace()
                .find(|w| {
                    w.starts_with("https://")
                        && (w.contains("zoom.") || w.contains("meet.") || w.contains("teams."))
                })
                .map(str::to_string)
        });
    Some(CalEvent {
        account: account.into(),
        calendar: cal["id"].as_str().unwrap_or("").into(),
        calendar_name: cal["summaryOverride"]
            .as_str()
            .or(cal["summary"].as_str())
            .unwrap_or("")
            .into(),
        color: cal["backgroundColor"].as_str().unwrap_or("#888888").into(),
        id: e["id"].as_str().unwrap_or("").into(),
        title: e["summary"].as_str().unwrap_or("(no title)").into(),
        start,
        end,
        all_day,
        location,
        call,
        rsvp,
        organizer: e["organizer"]["email"].as_str().unwrap_or("").into(),
    })
}

/// One account's events: every calendar it shows in Google Calendar, each event with its
/// iCalendar uid (the same meeting on two accounts has the same uid).
async fn account_events(
    dir: &Path,
    account: &str,
    min: &str,
    max: &str,
) -> R<Vec<(String, CalEvent)>> {
    let cals = get(dir, account, &format!("{CAL}/users/me/calendarList")).await?;
    let cals: Vec<Value> = cals["items"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|c| c["selected"].as_bool() == Some(true) && c["hidden"].as_bool() != Some(true))
        .collect();
    let lists = futures::future::join_all(cals.iter().map(|c| async move {
        let url = format!(
            "{CAL}/calendars/{}/events?singleEvents=true&orderBy=startTime&maxResults=250&timeMin={}&timeMax={}",
            enc(c["id"].as_str().unwrap_or("")),
            enc(min),
            enc(max)
        );
        get(dir, account, &url).await
    }))
    .await;
    let mut out = Vec::new();
    for (c, l) in cals.iter().zip(lists) {
        for e in l?["items"].as_array().cloned().unwrap_or_default() {
            if let Some(ev) = event_of(account, c, &e) {
                let uid = e["iCalUID"].as_str().unwrap_or(&ev.id).to_string();
                out.push((format!("{uid}@{}", ev.start), ev));
            }
        }
    }
    Ok(out)
}

async fn events(dir: &Path, from: i64, to: i64) -> R<GoogleResp> {
    let (min, max) = (rfc3339(from), rfc3339(to));
    let list = accounts(dir);
    let all =
        futures::future::join_all(list.iter().map(|a| account_events(dir, a, &min, &max))).await;
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    let mut errors = Vec::new();
    for (a, r) in list.iter().zip(all) {
        match r {
            // An event the user was invited to sits on the inviting calendar and on theirs: once,
            // from the account that can answer it.
            Ok(evs) => out.extend(evs),
            Err(e) => errors.push(format!("{a}: {e}")),
        }
    }
    if out.is_empty() && !errors.is_empty() {
        return Err(errors.join("; "));
    }
    out.sort_by_key(|(_, e)| (e.rsvp.is_none(), e.start));
    let mut out: Vec<CalEvent> = out
        .into_iter()
        .filter(|(k, _)| seen.insert(k.clone()))
        .map(|(_, e)| e)
        .collect();
    out.sort_by_key(|e| (e.start, !e.all_day));
    Ok(GoogleResp::Events(out))
}

async fn rsvp(
    dir: &Path,
    account: &str,
    calendar: &str,
    event: &str,
    answer: Rsvp,
) -> R<GoogleResp> {
    let url = format!("{CAL}/calendars/{}/events/{}", enc(calendar), enc(event));
    let mut e = get(dir, account, &url).await?;
    let status = match answer {
        Rsvp::Yes => "accepted",
        Rsvp::No => "declined",
        Rsvp::Maybe => "tentative",
    };
    let attendees = e["attendees"]
        .as_array_mut()
        .ok_or("you are not a guest of this event")?;
    let me = attendees
        .iter_mut()
        .find(|a| a["self"].as_bool() == Some(true))
        .ok_or("you are not a guest of this event")?;
    me["responseStatus"] = json!(status);
    let body = json!({ "attendees": e["attendees"] });
    let url = format!("{url}?sendUpdates=all");
    send_json(dir, account, reqwest::Method::PATCH, &url, &body).await?;
    Ok(GoogleResp::Done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_links_address_follows_its_words_and_references_decode() {
        let h = "<p>Get it: <a href=\"https://x.test/d?a=1&amp;b=2\" style=\"c\">Download data</a></p>\
                 <p>&#160;</p><p>Help &#183; Privacy &rsquo;&#x2019; <a href='https://y.test'>https://y.test</a></p>\
                 <a href=\"mailto:a@b\">mail</a> &bogus; & done";
        assert_eq!(
            html_text(h),
            "Get it: Download data <https://x.test/d?a=1&b=2>\n\nHelp · Privacy ’’ https://y.test\nmail &bogus; & done"
        );
    }

    #[test]
    fn html_mail_reads_as_text() {
        let h = "<html><head><style>p{}</style></head><body><p>Hi &amp; bye</p><div>two<br>three</div></body></html>";
        assert_eq!(html_text(h), "Hi & bye\n\ntwo\nthree");
    }

    #[test]
    fn forms_encode_reserved_characters() {
        assert_eq!(
            form(&[("a", "x y&z"), ("s", "h://1")]),
            "a=x%20y%26z&s=h%3A%2F%2F1"
        );
    }

    #[test]
    fn an_invitation_carries_the_users_answer_and_the_call() {
        let cal = json!({"id": "me@x", "summary": "Me", "backgroundColor": "#ff0000"});
        let e = json!({
            "id": "e1", "summary": "Standup", "status": "confirmed",
            "start": {"dateTime": "2026-12-16T09:00:00+03:00"},
            "end": {"dateTime": "2026-12-16T09:15:00+03:00"},
            "organizer": {"email": "boss@x"},
            "attendees": [{"email": "me@x", "self": true, "responseStatus": "accepted"}],
            "hangoutLink": "https://meet.google.com/abc"
        });
        let ev = event_of("me@x", &cal, &e).unwrap();
        assert_eq!(ev.rsvp, Some(Rsvp::Yes));
        assert_eq!(ev.call.as_deref(), Some("https://meet.google.com/abc"));
        assert_eq!(ev.start, 1_797_400_800_000);
        let day =
            json!({"id": "e2", "start": {"date": "2026-12-16"}, "end": {"date": "2026-12-17"}});
        let ev = event_of("me@x", &cal, &day).unwrap();
        assert!(ev.all_day && ev.rsvp.is_none());
    }

    #[test]
    fn each_account_has_its_own_vault_name() {
        assert_eq!(
            refresh_name("cem@exposureai.org"),
            "GOOGLE_REFRESH_CEM_EXPOSUREAI_ORG"
        );
        assert!(crate::keys::valid_name(&refresh_name("a.b+c@gmail.com")));
    }

    #[test]
    fn gmail_bodies_decode_with_or_without_padding() {
        assert_eq!(b64_text(&URL_SAFE_NO_PAD.encode("héllo")), "héllo");
        assert_eq!(
            b64_text(&base64::engine::general_purpose::URL_SAFE.encode("héllo!")),
            "héllo!"
        );
    }
}
