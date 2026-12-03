//! The invariants the proxy takes from this crate without checking: who is
//! on the other end of a connection, which headers cross, and WebSocket
//! frames. Held to property tests here; `kani_proofs.rs` proves the frame
//! arithmetic.

use bytes::BytesMut;
use http::{HeaderMap, HeaderName, HeaderValue};
use proptest::prelude::*;

use crate::headers::{HOP_BY_HOP, forwardable, is_tailnet_header};
use crate::peer;
use crate::server::TcpEnds;
use crate::ws::{self, Frame};

fn cases(default: u32) -> ProptestConfig {
    ProptestConfig::with_cases(
        std::env::var("PROPTEST_CASES")
            .ok()
            .and_then(|n| n.parse().ok())
            .unwrap_or(default),
    )
}

/// An IPv4 address as `/proc/net/tcp` writes it.
fn hex4(ip: [u8; 4]) -> String {
    format!("{:08X}", u32::from_ne_bytes(ip))
}

/// A `/proc/net/tcp` row from `(client port, server port)` to the other,
/// in state `st`, owned by `uid`.
fn row(i: usize, from: u16, to: u16, st: &str, uid: u32) -> String {
    let lo = hex4([127, 0, 0, 1]);
    format!(
        "{i:4}: {lo}:{from:04X} {lo}:{to:04X} {st} 00000000:00000000 00:00000000 00000000 {uid:5} 0 0 1\n"
    )
}

const HEADER: &str = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n";

fn ends(client: u16, server: u16) -> TcpEnds {
    TcpEnds::new(
        format!("127.0.0.1:{client}").parse().unwrap(),
        format!("127.0.0.1:{server}").parse().unwrap(),
    )
}

/// A client that sends its request and closes at once leaves a time-wait
/// socket, which the kernel lists with uid 0. It used to read as root's,
/// so any local user's request under the tailnet's private path passed
/// for tailscaled's and its identity headers were believed.
#[test]
fn a_closed_client_end_is_nobodys_not_roots() {
    let table = format!(
        "{HEADER}{}{}",
        row(0, 41652, 7567, "06", 0),
        row(1, 41653, 7567, "05", 0)
    );
    assert_eq!(peer::find(&table, &ends(41652, 7567)), None, "TIME_WAIT");
    assert_eq!(peer::find(&table, &ends(41653, 7567)), None, "FIN_WAIT2");
    let table = format!("{HEADER}{}", row(0, 41652, 7567, "01", 1000));
    assert_eq!(peer::find(&table, &ends(41652, 7567)), Some(1000));
}

/// The same, against this machine's kernel: once the client has hung up,
/// its row says uid 0 whoever owned it (Linux 6.8 lists a closed socket
/// still sending its FIN, `FIN_WAIT1`, so too), and the lookup finds no
/// owner.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_client_that_hung_up_is_not_taken_for_root() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut client = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (mut server, peer_addr) = listener.accept().await.unwrap();
    let ends = TcpEnds::new(peer_addr, server.local_addr().unwrap());
    client.write_all(b"GET / HTTP/1.1\r\n\r\n").await.unwrap();
    drop(client);
    // The request, then the client's FIN.
    let mut read = Vec::new();
    server.read_to_end(&mut read).await.unwrap();
    // The client's row is still listed, with uid 0 whoever owned it.
    let port = format!(":{:04X} ", peer_addr.port());
    let table = std::fs::read_to_string("/proc/net/tcp").unwrap();
    let listed = table
        .lines()
        .filter(|l| {
            l.split_whitespace()
                .nth(1)
                .is_some_and(|own| format!("{own} ").ends_with(&port))
        })
        .map(|l| l.split_whitespace().take(8).collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>();
    eprintln!("the client's end, closed: {listed:?}");
    assert_eq!(peer::uid(&ends), None);
    assert_eq!(ends.owner(), None);
}

proptest! {
    #![proptest_config(cases(256))]

    /// Whatever else the table lists, the owner found is that of the open
    /// socket whose ends are the connection's, or none.
    #[test]
    fn the_owner_is_the_open_client_ends_or_none(
        rows in prop::collection::vec(
            (prop::sample::select(vec![41652u16, 41653, 7567]),
             prop::sample::select(vec![7567u16, 41652, 8080]),
             prop::sample::select(vec!["01", "02", "05", "06", "08", "0A"]),
             prop::sample::select(vec![0u32, 1000, 1001])),
            0..8,
        ),
    ) {
        let table: String = std::iter::once(HEADER.to_owned())
            .chain(rows.iter().enumerate().map(|(i, (f, t, st, uid))| row(i, *f, *t, st, *uid)))
            .collect();
        let expected = rows
            .iter()
            .find(|(f, t, st, _)| (*f, *t, *st) == (41652, 7567, "01"))
            .map(|r| r.3);
        prop_assert_eq!(peer::find(&table, &ends(41652, 7567)), expected);
    }

    /// Any text at all as the table: an answer, never a panic.
    #[test]
    fn any_table_is_read_without_panicking(table in ".{0,300}") {
        let _ = peer::find(&table, &ends(41652, 7567));
    }

    /// No hop-by-hop header, tailnet header, local credential, cookie or
    /// slopmax header crosses to a provider, however the client spelled it;
    /// every other header crosses unchanged.
    #[test]
    fn only_forwardable_headers_cross(
        headers in prop::collection::vec(
            (prop_oneof![
                prop::sample::select(vec![
                    "Connection", "Keep-Alive", "TE", "Trailer", "Transfer-Encoding", "Upgrade",
                    "Proxy-Authorization", "Proxy-Connection", "Proxy-Authenticate",
                    "Tailscale-User-Login", "TAILSCALE-USER-NAME", "X-Forwarded-For",
                    "x-forwarded-host", "Forwarded", "Host", "Content-Length", "Authorization",
                    "X-Api-Key", "Cookie", "X-Slopmax-Affinity", "User-Agent", "Anthropic-Beta",
                    "Accept-Encoding", "x-claude-code-session-id",
                ]).prop_map(str::to_owned),
                "[A-Za-z][A-Za-z0-9-]{0,12}",
            ],
            "[ -~]{0,16}"),
            0..12,
        ),
    ) {
        let mut client = HeaderMap::new();
        for (name, value) in &headers {
            client.append(
                HeaderName::from_bytes(name.as_bytes()).unwrap(),
                HeaderValue::from_str(value).unwrap(),
            );
        }
        let forwarded = forwardable(&client);
        let crosses = |name: &str| {
            !(HOP_BY_HOP.contains(&name)
                || is_tailnet_header(name)
                || name.starts_with("x-slopmax-")
                || matches!(name, "host" | "content-length" | "authorization" | "x-api-key" | "cookie"))
        };
        for name in forwarded.keys() {
            prop_assert!(crosses(name.as_str()), "{} crossed", name);
        }
        for name in client.keys() {
            if crosses(name.as_str()) {
                let sent: Vec<_> = client.get_all(name).iter().collect();
                let got: Vec<_> = forwarded.get_all(name).iter().collect();
                prop_assert_eq!(sent, got);
            }
        }
    }

    /// Every frame the writer makes reads back as itself, masked or not,
    /// whatever the payload's length form, however the bytes are split.
    #[test]
    fn written_frames_read_back_split_anywhere(
        opcode in prop::sample::select(vec![0x1u8, 0x2, 0x8, 0x9, 0xA]),
        payload in prop_oneof![
            prop::collection::vec(any::<u8>(), 0..=125),
            prop::collection::vec(any::<u8>(), 126..=300),
            prop::sample::select(vec![65_535usize, 65_536]).prop_map(|n| vec![7u8; n]),
        ],
        key in proptest::option::of(any::<[u8; 4]>()),
        cut in any::<prop::sample::Index>(),
    ) {
        // Control frames are short.
        let mut payload = payload;
        if opcode >= 0x8 {
            payload.truncate(125);
        }
        let mut frame = Vec::new();
        ws::encode(&mut frame, opcode, &payload, key);
        let cut = cut.index(frame.len() + 1);
        let mut buf = BytesMut::from(&frame[..cut]);
        if cut < frame.len() {
            prop_assert_eq!(ws::parse(&mut buf).unwrap(), None);
            buf.extend_from_slice(&frame[cut..]);
        }
        let parsed = ws::parse(&mut buf).unwrap();
        prop_assert_eq!(parsed, Some(Frame { fin: true, opcode, payload }));
        prop_assert!(buf.is_empty());
    }

    /// Any bytes at all: a frame, a wait for more, or an error, never a
    /// panic; and a frame takes no more than the bytes it came in.
    #[test]
    fn any_bytes_parse_or_are_refused(bytes in prop::collection::vec(any::<u8>(), 0..200)) {
        let mut buf = BytesMut::from(&bytes[..]);
        if let Ok(Some(frame)) = ws::parse(&mut buf) {
            prop_assert!(frame.payload.len() + 2 + buf.len() <= bytes.len());
        }
    }

    /// A close frame's reason is cut to fit, between characters: what goes
    /// out is UTF-8, as RFC 6455 requires, and as much of the reason as
    /// fits.
    #[test]
    fn close_reasons_are_cut_between_characters(code in any::<u16>(), reason in "\\PC{0,130}") {
        let data = ws::close_payload(code, &reason);
        prop_assert!(data.len() <= 125);
        prop_assert_eq!(u16::from_be_bytes([data[0], data[1]]), code);
        let sent = std::str::from_utf8(&data[2..]);
        prop_assert!(sent.is_ok());
        let sent = sent.unwrap();
        prop_assert!(reason.starts_with(sent));
        let next = reason[sent.len()..].chars().next();
        prop_assert!(next.is_none_or(|c| sent.len() + c.len_utf8() > 123));
    }
}

/// A reason whose 123rd byte falls inside a character used to be cut there,
/// leaving bytes that are not UTF-8 in the close frame.
#[test]
fn a_reason_cut_inside_a_character_stays_utf8() {
    let reason = format!("{}é", "x".repeat(122));
    let data = ws::close_payload(1000, &reason);
    assert_eq!(&data[2..], "x".repeat(122).as_bytes());
}
