//! Grok's banked limit resets: the reset coupons a SuperGrok account can
//! hold, each of which resets its usage on the spot.
//!
//! grok.com lists and spends them through its billing service, in gRPC-Web,
//! and takes the CLI's own token for it. Spending one has no idempotency
//! key, so a redemption is sent once, never retried; slopmax answers a
//! caller's repeat of a request it already settled from what it recorded.

use std::collections::VecDeque;
use std::sync::Mutex;

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use http::HeaderMap;

use crate::account::Account;
use crate::log;
use crate::net::Client;
use crate::net::client::RequestBuilder;
use crate::provider::BoxFuture;
use crate::provider::credits::{Credit, Outcome, ResetCredits};
use crate::time::Timestamp;

/// grok.com's billing service, as its pages call it.
pub const SERVICE: &str = "https://grok.com/prod_mc_billing.ConsumerUiSvc";
/// Lists an account's coupons: an empty request.
pub const LIST: &str = "https://grok.com/prod_mc_billing.ConsumerUiSvc/GetRemainingResets";
/// Spends one: the coupon's token id.
pub const REDEEM: &str = "https://grok.com/prod_mc_billing.ConsumerUiSvc/RedeemReset";

/// What a coupon is called where slopmax lists it.
const TITLE: &str = "Usage reset";

/// How many settled requests are remembered, for answering a repeat.
const REMEMBERED: usize = 64;

pub struct Credits;

/// Requests already settled, by account and the caller's request id.
static SETTLED: Mutex<VecDeque<(String, Outcome)>> = Mutex::new(VecDeque::new());

impl ResetCredits for Credits {
    /// Grok's billing keeps no count of them, so they are listed hourly.
    fn counted(&self) -> bool {
        false
    }

    fn list<'a>(
        &'a self,
        http: &'a Client,
        account: &'a Account,
        _agent: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Vec<Credit>>> {
        Box::pin(list(http, account))
    }

    fn redeem<'a>(
        &'a self,
        http: &'a Client,
        account: &'a Account,
        _agent: Option<&'a str>,
        credit: Option<&'a str>,
        request: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Outcome>> {
        Box::pin(redeem(http, account, credit, request))
    }
}

/// A call to the billing service, as grok.com's CLI sign-in makes it.
fn call(http: &Client, url: &str, account: &Account, message: &[u8]) -> RequestBuilder {
    http.post(url)
        .bearer_auth(&account.tokens.access_token)
        .header("content-type", "application/grpc-web+proto")
        .header("accept", "application/grpc-web+proto")
        .header("x-grpc-web", "1")
        .header("x-xai-token-auth", "xai-grok-cli")
        .body(frame(message))
}

/// Sends `message` and reads the answer: its message when the call
/// succeeded, else the gRPC status and message.
async fn send(
    http: &Client,
    url: &str,
    account: &Account,
    message: &[u8],
) -> Result<Result<Vec<u8>, Status>> {
    let response = call(http, url, account, message).send().await?;
    let status = response.status();
    if !status.is_success() {
        bail!("grok.com answered {status}");
    }
    let headers = response.headers().clone();
    let body = response.bytes().await?;
    answer(&headers, &body)
}

async fn list(http: &Client, account: &Account) -> Result<Vec<Credit>> {
    match send(http, LIST, account, &[])
        .await
        .context("listing limit resets")?
    {
        Ok(message) => Ok(available(
            decode_list(&message).context("unexpected limit reset list")?,
            Timestamp::now(),
        )),
        Err(status) => bail!("listing limit resets failed ({status})"),
    }
}

/// The coupons that can be spent now, soonest-expiring first.
fn available(mut coupons: Vec<Credit>, now: Timestamp) -> Vec<Credit> {
    coupons.retain(|c| {
        c.granted_at.is_none_or(|at| at <= now) && c.expires_at.is_none_or(|at| at > now)
    });
    coupons.sort_by_key(|c| c.expires_at.unwrap_or(Timestamp::MAX));
    coupons
}

/// Spends `credit`, or the soonest to expire. The coupon is looked up first,
/// so one already spent or lapsed is never sent; then it is sent once.
async fn redeem(
    http: &Client,
    account: &Account,
    credit: Option<&str>,
    request: Option<&str>,
) -> Result<Outcome> {
    let key = request.map(|request| format!("{}:{request}", account.id));
    if let Some(outcome) = key.as_deref().and_then(settled) {
        return Ok(outcome);
    }
    let listed = list(http, account).await?;
    let coupon = match credit {
        Some(id) => listed.iter().find(|c| c.id == id),
        None => listed.first(),
    };
    let Some(coupon) = coupon else {
        return Ok(Outcome::NoCredit);
    };
    let outcome = match send(http, REDEEM, account, &encode_redeem(&coupon.id)).await {
        Ok(Ok(_)) => Outcome::Reset,
        Ok(Err(status)) => match status.code {
            NOT_FOUND => Outcome::NoCredit,
            ALREADY_EXISTS => Outcome::AlreadyRedeemed,
            FAILED_PRECONDITION | RESOURCE_EXHAUSTED => {
                log::info!("{}: Grok kept its limit reset ({status})", account.id);
                Outcome::Declined
            }
            _ => bail!("using a limit reset failed ({status})"),
        },
        // The coupon may or may not have been spent: it is not sent again.
        Err(e) => {
            return Err(e.context(
                "using a limit reset went unanswered; `slopmax status` shows whether it was spent",
            ));
        }
    };
    if let Some(key) = key {
        settle(key, outcome);
    }
    Ok(outcome)
}

fn settled(key: &str) -> Option<Outcome> {
    let settled = SETTLED.lock().unwrap_or_else(|p| p.into_inner());
    settled.iter().find(|(k, _)| k == key).map(|(_, o)| *o)
}

fn settle(key: String, outcome: Outcome) {
    let mut settled = SETTLED.lock().unwrap_or_else(|p| p.into_inner());
    if settled.len() >= REMEMBERED {
        settled.pop_front();
    }
    settled.push_back((key, outcome));
}

/// A call's gRPC status, when it is not OK.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub code: u32,
    pub message: String,
}

impl std::fmt::Display for Status {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.message.as_str() {
            "" => write!(f, "gRPC status {}", self.code),
            message => write!(f, "gRPC status {}: {message}", self.code),
        }
    }
}

/// gRPC's status codes slopmax gives or reads a meaning in.
pub const OK: u32 = 0;
pub const NOT_FOUND: u32 = 5;
pub const ALREADY_EXISTS: u32 = 6;
pub const RESOURCE_EXHAUSTED: u32 = 8;
pub const FAILED_PRECONDITION: u32 = 9;
pub const UNAVAILABLE: u32 = 14;
pub const UNAUTHENTICATED: u32 = 16;

/// A gRPC-Web data frame holding `message`.
pub fn frame(message: &[u8]) -> Vec<u8> {
    framed(0x00, message)
}

/// A gRPC-Web trailer frame with the call's status.
pub fn trailer(code: u32, message: &str) -> Vec<u8> {
    let mut text = format!("grpc-status:{code}\r\n");
    if !message.is_empty() {
        let escaped: String = message
            .bytes()
            .map(|b| match b {
                b' '..=b'~' if b != b'%' => (b as char).to_string(),
                _ => format!("%{b:02X}"),
            })
            .collect();
        text.push_str(&format!("grpc-message:{escaped}\r\n"));
    }
    framed(0x80, text.as_bytes())
}

fn framed(flag: u8, payload: &[u8]) -> Vec<u8> {
    let length = u32::try_from(payload.len()).unwrap_or(u32::MAX);
    let mut out = Vec::with_capacity(5 + payload.len());
    out.push(flag);
    out.extend_from_slice(&length.to_be_bytes());
    out.extend_from_slice(payload);
    out
}

/// A gRPC-Web body in its text form (`application/grpc-web-text`), which
/// survives being carried in a JSON string.
pub fn to_text(body: &[u8]) -> String {
    STANDARD.encode(body)
}

/// A body in either form: base64 text, or the bytes themselves.
pub fn from_text(body: &str) -> Vec<u8> {
    let trimmed = body.trim();
    match STANDARD.decode(trimmed) {
        Ok(bytes) if !trimmed.is_empty() => bytes,
        _ => body.as_bytes().to_vec(),
    }
}

/// The first message of a gRPC-Web body, if there is one.
pub fn message(body: &[u8]) -> Option<Vec<u8>> {
    frames(body)
        .ok()?
        .into_iter()
        .find(|(flag, _)| flag & 0x80 == 0)
        .map(|(_, payload)| payload)
}

fn frames(mut body: &[u8]) -> Result<Vec<(u8, Vec<u8>)>> {
    let mut frames = Vec::new();
    while !body.is_empty() {
        if body.len() < 5 {
            bail!("truncated gRPC-Web frame");
        }
        let length = u32::from_be_bytes([body[1], body[2], body[3], body[4]]) as usize;
        let rest = &body[5..];
        if length > rest.len() {
            bail!("truncated gRPC-Web frame");
        }
        frames.push((body[0], rest[..length].to_vec()));
        body = &rest[length..];
    }
    Ok(frames)
}

/// The message of a gRPC-Web answer, or its status when that is not OK. A
/// status is needed, in the headers or a trailer: without one the call
/// could have failed anywhere.
fn answer(headers: &HeaderMap, body: &[u8]) -> Result<Result<Vec<u8>, Status>> {
    let mut status = header_status(headers);
    let mut message = None;
    for (flag, payload) in frames(body)? {
        if flag & 0x80 != 0 {
            if let Some(found) = trailer_status(&payload) {
                status = Some(found);
            }
        } else if message.is_none() {
            message = Some(payload);
        }
    }
    match status {
        Some(status) if status.code == OK => Ok(Ok(message.unwrap_or_default())),
        Some(status) => Ok(Err(status)),
        None => Err(anyhow!("grok.com gave no gRPC status")),
    }
}

fn header_status(headers: &HeaderMap) -> Option<Status> {
    let code = headers
        .get("grpc-status")?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()?;
    let message = headers
        .get("grpc-message")
        .and_then(|v| v.to_str().ok())
        .map(unescape)
        .unwrap_or_default();
    Some(Status { code, message })
}

fn trailer_status(payload: &[u8]) -> Option<Status> {
    let text = String::from_utf8_lossy(payload);
    let mut code = None;
    let mut message = String::new();
    for line in text.split("\r\n").flat_map(|l| l.split('\n')) {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        match key.trim().to_ascii_lowercase().as_str() {
            "grpc-status" => code = value.trim().parse().ok(),
            "grpc-message" => message = unescape(value.trim()),
            _ => {}
        }
    }
    Some(Status {
        code: code?,
        message,
    })
}

/// A `grpc-message`, percent-decoded.
fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => match (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                (Some(hi), Some(lo)) => {
                    out.push((hi * 16 + lo) as u8);
                    i += 3;
                    continue;
                }
                _ => out.push(b'%'),
            },
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).chars().take(200).collect()
}

// Protobuf, as far as these two calls go.

fn varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push((value as u8 & 0x7f) | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

fn read_varint(bytes: &[u8], at: &mut usize) -> Result<u64> {
    let mut value = 0u64;
    for shift in 0..10 {
        let Some(&byte) = bytes.get(*at) else {
            bail!("truncated varint");
        };
        *at += 1;
        value |= u64::from(byte & 0x7f) << (7 * shift);
        if byte & 0x80 == 0 {
            return Ok(value);
        }
    }
    bail!("overlong varint")
}

/// A message's fields: number, and the bytes of each length-delimited one
/// (other kinds are skipped).
fn fields(bytes: &[u8]) -> Result<Vec<(u64, &[u8])>> {
    let mut at = 0;
    let mut out = Vec::new();
    while at < bytes.len() {
        let tag = read_varint(bytes, &mut at)?;
        match tag & 7 {
            0 => {
                read_varint(bytes, &mut at)?;
            }
            1 => at += 8,
            2 => {
                let length = usize::try_from(read_varint(bytes, &mut at)?)?;
                let end = at.checked_add(length).filter(|&end| end <= bytes.len());
                let Some(end) = end else {
                    bail!("truncated field");
                };
                out.push((tag >> 3, &bytes[at..end]));
                at = end;
            }
            5 => at += 4,
            kind => bail!("unexpected wire type {kind}"),
        }
        if at > bytes.len() {
            bail!("truncated field");
        }
    }
    Ok(out)
}

fn bytes_field(out: &mut Vec<u8>, number: u64, bytes: &[u8]) {
    varint(out, number << 3 | 2);
    varint(out, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

/// A `google.protobuf.Timestamp`'s seconds.
fn seconds(bytes: &[u8]) -> Result<Option<Timestamp>> {
    let mut at = 0;
    while at < bytes.len() {
        let tag = read_varint(bytes, &mut at)?;
        match tag & 7 {
            0 => {
                let value = read_varint(bytes, &mut at)?;
                if tag >> 3 == 1 {
                    return Ok(i64::try_from(value)
                        .ok()
                        .and_then(Timestamp::from_second)
                        .filter(|_| value > 0));
                }
            }
            _ => break,
        }
    }
    Ok(None)
}

/// A `google.protobuf.Timestamp` of whole seconds.
fn timestamp(at: Timestamp) -> Vec<u8> {
    let mut message = Vec::new();
    varint(&mut message, 1 << 3);
    varint(&mut message, u64::try_from(at.as_second()).unwrap_or(0));
    message
}

/// `GetRemainingResetsResponse`: field 10 holds each coupon, whose field 10
/// is its token id, 20 when it starts and 30 when it ends.
pub fn decode_list(message: &[u8]) -> Result<Vec<Credit>> {
    let mut coupons = Vec::new();
    for (number, coupon) in fields(message)? {
        if number != 10 {
            continue;
        }
        let mut credit = Credit {
            title: Some(TITLE.into()),
            ..Credit::default()
        };
        for (number, value) in fields(coupon)? {
            match number {
                10 => credit.id = String::from_utf8_lossy(value).trim().to_owned(),
                20 => credit.granted_at = seconds(value)?,
                30 => credit.expires_at = seconds(value)?,
                _ => {}
            }
        }
        let id_ok =
            (1..=200).contains(&credit.id.len()) && credit.id.chars().all(|c| c.is_ascii_graphic());
        if id_ok {
            coupons.push(credit);
        }
    }
    Ok(coupons)
}

/// The `GetRemainingResetsResponse` listing `credits`, as grok.com sends it.
pub fn encode_list(credits: &[Credit]) -> Vec<u8> {
    let mut out = Vec::new();
    for credit in credits {
        let mut coupon = Vec::new();
        bytes_field(&mut coupon, 10, credit.id.as_bytes());
        if let Some(at) = credit.granted_at {
            bytes_field(&mut coupon, 20, &timestamp(at));
        }
        if let Some(at) = credit.expires_at {
            bytes_field(&mut coupon, 30, &timestamp(at));
        }
        bytes_field(&mut out, 10, &coupon);
    }
    out
}

/// `RedeemResetRequest`: field 1 is the coupon's token id.
pub fn encode_redeem(token: &str) -> Vec<u8> {
    let mut out = Vec::new();
    bytes_field(&mut out, 1, token.as_bytes());
    out
}

/// The token id a `RedeemResetRequest` names.
pub fn decode_redeem(message: &[u8]) -> Option<String> {
    fields(message)
        .ok()?
        .into_iter()
        .find(|(number, _)| *number == 1)
        .map(|(_, token)| String::from_utf8_lossy(token).trim().to_owned())
        .filter(|token| !token.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ts(second: i64) -> Timestamp {
        Timestamp::from_second(second).unwrap()
    }

    fn coupon(id: &str, start: Option<i64>, end: Option<i64>) -> Credit {
        Credit {
            id: id.into(),
            title: Some(TITLE.into()),
            granted_at: start.map(ts),
            expires_at: end.map(ts),
            ..Credit::default()
        }
    }

    #[test]
    fn coupons_round_trip_and_list_soonest_first() {
        let listed = vec![
            coupon("late", Some(1_000), Some(9_000)),
            coupon("soon", Some(1_000), Some(5_000)),
            coupon("open", None, None),
            coupon("lapsed", Some(1_000), Some(1_500)),
            coupon("upcoming", Some(3_000), Some(9_500)),
        ];
        let message = encode_list(&listed);
        assert_eq!(decode_list(&message).unwrap(), listed);
        let ids: Vec<String> = available(decode_list(&message).unwrap(), ts(2_000))
            .into_iter()
            .map(|c| c.id)
            .collect();
        assert_eq!(ids, ["soon", "late", "open"]);
    }

    #[test]
    fn redeem_requests_name_the_token() {
        let message = encode_redeem("tok-1");
        assert_eq!(message, b"\x0a\x05tok-1");
        assert_eq!(decode_redeem(&message).as_deref(), Some("tok-1"));
        assert_eq!(decode_redeem(&[]), None);
    }

    #[test]
    fn answers_need_a_status_and_carry_it_in_a_trailer_or_the_headers() {
        let none = HeaderMap::new();
        let mut body = frame(&encode_redeem("x"));
        body.extend(trailer(OK, ""));
        assert_eq!(answer(&none, &body).unwrap().unwrap(), encode_redeem("x"));
        let refused = trailer(NOT_FOUND, "no such token: 100%");
        let status = answer(&none, &refused).unwrap().unwrap_err();
        assert_eq!(status.code, NOT_FOUND);
        assert_eq!(status.message, "no such token: 100%");
        assert!(answer(&none, &frame(b"")).is_err(), "no status at all");
        let mut headers = HeaderMap::new();
        headers.insert("grpc-status", "16".parse().unwrap());
        headers.insert("grpc-message", "bad%20token".parse().unwrap());
        let status = answer(&headers, &[]).unwrap().unwrap_err();
        assert_eq!((status.code, status.message.as_str()), (16, "bad token"));
        assert!(answer(&none, &[0, 0, 0, 0, 9, 1]).is_err(), "truncated");
    }

    #[test]
    fn text_bodies_are_base64_and_raw_ones_pass_through() {
        let body = frame(&encode_redeem("tok"));
        assert_eq!(from_text(&to_text(&body)), body);
        assert_eq!(
            message(&from_text(&to_text(&body))).unwrap(),
            encode_redeem("tok")
        );
        let raw = String::from_utf8(body.clone()).unwrap();
        assert_eq!(from_text(&raw), body);
    }

    #[test]
    fn malformed_lists_are_errors_not_empty() {
        assert!(decode_list(&[0x52, 0x09, 0x52]).is_err());
        assert!(decode_list(&[0xff; 11]).is_err());
        assert!(decode_list(&[]).unwrap().is_empty());
    }
}
