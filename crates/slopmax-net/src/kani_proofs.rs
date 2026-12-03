//! Kani proofs of the WebSocket frame arithmetic (`mise run kani`). Each
//! holds for every input within its stated bounds; overflow, out-of-bounds
//! indexing and panics count as failures.

use crate::ws::{self, Head, Masks};

/// The mask generator never reaches the all-zero state it could not leave
/// (xorshift fixes zero), so masks never stop changing: it starts odd, and
/// every step from a state that is not zero leads to one that is not.
#[kani::proof]
fn mask_states_never_reach_zero() {
    let state: u64 = kani::any();
    kani::assume(state != 0);
    let mut masks = Masks(state);
    let _ = masks.next();
    assert_ne!(masks.0, 0);
}

/// Any bytes at all, up to the longest header (2 bytes, 8 of length, a
/// 4-byte key): the header reads without panicking or overflowing, or
/// waits for more, or is refused; one it reads lies within what it was
/// given, and its payload's end within the message limit.
#[kani::proof]
#[kani::unwind(15)]
fn any_header_reads_or_is_refused() {
    const N: usize = 14;
    let bytes: [u8; N] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= N);
    if let Ok(Some(Head {
        fin,
        opcode,
        key,
        at,
        end,
    })) = ws::head(&bytes[..len])
    {
        let mask = if bytes[1] & 0x80 != 0 { 4 } else { 0 };
        let header = match bytes[1] & 0x7F {
            126 => 4,
            127 => 10,
            _ => 2,
        } + mask;
        assert_eq!(at, header);
        assert!(at <= len);
        assert!(end >= at && end - at <= ws::MAX_MESSAGE);
        assert_eq!(key.is_some(), mask == 4);
        assert_eq!(opcode, bytes[0] & 0x0F);
        assert_eq!(fin, bytes[0] & 0x80 != 0);
        // Control frames are short and whole.
        assert!(opcode < 0x8 || (fin && end - at <= 125));
    }
}

/// The header written for any opcode, any key or none, and any payload
/// length (each length form, up to the largest a message may be) reads
/// back as written.
#[kani::proof]
#[kani::unwind(20)]
fn written_headers_read_back() {
    let opcode: u8 = kani::any();
    kani::assume(matches!(opcode, 0x1 | 0x2 | 0x8 | 0x9 | 0xA));
    let n: usize = kani::any();
    kani::assume(n <= ws::MAX_MESSAGE && (opcode < 0x8 || n <= 125));
    let key: Option<[u8; 4]> = kani::any();
    // The header alone: what `encode` writes before the payload.
    let mut frame = Vec::new();
    frame.push(0x80 | opcode);
    let mask_bit = if key.is_some() { 0x80 } else { 0 };
    if n < 126 {
        frame.push(mask_bit | n as u8);
    } else if n <= usize::from(u16::MAX) {
        frame.push(mask_bit | 126);
        frame.extend_from_slice(&(n as u16).to_be_bytes());
    } else {
        frame.push(mask_bit | 127);
        frame.extend_from_slice(&(n as u64).to_be_bytes());
    }
    if let Some(key) = key {
        frame.extend_from_slice(&key);
    }
    let head = ws::head(&frame).ok().flatten();
    assert!(
        head == Some(Head {
            fin: true,
            opcode,
            key,
            at: frame.len(),
            end: frame.len() + n,
        })
    );
}

/// Masking, eight bytes at a time and then one by one, is each byte XORed
/// with the key's byte at its position, for any key and any payload up to
/// 17 bytes (two whole words and a tail of every length); so unmasking a
/// frame gives back exactly what was masked.
#[kani::proof]
#[kani::unwind(18)]
fn masking_is_xor_with_the_repeating_key() {
    const N: usize = 17;
    let data: [u8; N] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= N);
    let key: [u8; 4] = kani::any();
    let mut masked = data;
    ws::apply_mask(&mut masked[..len], key);
    for i in 0..len {
        assert_eq!(masked[i], data[i] ^ key[i % 4]);
    }
}
