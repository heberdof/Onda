//! DSD files written by the tests from bits they know, and the unpacking of what a device received.
//!
//! The "known" sound of a track is `Vec<Vec<u8>>`: one vector of bytes per channel, in playing
//! order, the first bit played in bit 7 of each byte (the order of the DSDIFF format, and the
//! order of the ALSA DSD formats).
#![allow(dead_code)]

use std::path::Path;

/// A pattern that shows a reversed bit order (asymmetric bytes at the start), swapped channels,
/// a dropped or repeated byte (every position of every channel has its own value), and the padding
/// of a `.dsf` taken as sound (the last byte of each channel is never zero).
pub fn bits(channels: usize, bytes: usize, seed: u64) -> Vec<Vec<u8>> {
    let head = [0x01u8, 0x80, 0xB2, 0x4D, 0xFF, 0x00, 0x69, 0x0F, 0x35, 0xC1];
    let mut x = seed.wrapping_mul(0x9E3779B97F4A7C15) | 1;
    (0..channels)
        .map(|c| {
            let mut v: Vec<u8> = (0..bytes)
                .map(|i| {
                    if i < head.len() {
                        head[(i + c * 3) % head.len()]
                    } else {
                        x ^= x << 13;
                        x ^= x >> 7;
                        x ^= x << 17;
                        (x >> 11) as u8
                    }
                })
                .collect();
            if let Some(last) = v.last_mut() {
                *last |= 0x81 ^ c as u8;
            }
            v
        })
        .collect()
}

/// Bit-reverses each byte (a `.dsf` may hold the first bit in bit 0).
pub fn reversed(v: &[u8]) -> Vec<u8> {
    v.iter().map(|b| b.reverse_bits()).collect()
}

/// A `.dsf` file: blocks of 4096 bytes per channel, channel after channel, the last block padded
/// with zeros. `lsb_first` is what real files hold (the first bit played is bit 0).
pub fn write_dsf(path: &Path, sound: &[Vec<u8>], rate: u32, lsb_first: bool) {
    const BLOCK: usize = 4096;
    let channels = sound.len();
    let bytes = sound[0].len();
    let blocks = bytes.div_ceil(BLOCK);
    let mut data = Vec::new();
    for b in 0..blocks {
        for ch in sound {
            let mut block: Vec<u8> = ch[b * BLOCK..bytes.min((b + 1) * BLOCK)].to_vec();
            if lsb_first {
                block = reversed(&block);
            }
            block.resize(BLOCK, 0);
            data.extend(block);
        }
    }
    let total = 28 + 52 + 12 + data.len();
    let mut f = Vec::new();
    f.extend(b"DSD ");
    f.extend(28u64.to_le_bytes());
    f.extend((total as u64).to_le_bytes());
    f.extend(0u64.to_le_bytes());
    f.extend(b"fmt ");
    f.extend(52u64.to_le_bytes());
    f.extend(1u32.to_le_bytes()); // format version
    f.extend(0u32.to_le_bytes()); // raw DSD
    let kind = match channels {
        1 => 1u32,
        2 => 2,
        n => n as u32 + 1,
    };
    f.extend(kind.to_le_bytes());
    f.extend((channels as u32).to_le_bytes());
    f.extend(rate.to_le_bytes());
    f.extend((if lsb_first { 1u32 } else { 8 }).to_le_bytes());
    f.extend((bytes as u64 * 8).to_le_bytes());
    f.extend((BLOCK as u32).to_le_bytes());
    f.extend(0u32.to_le_bytes());
    f.extend(b"data");
    f.extend((12 + data.len() as u64).to_le_bytes());
    f.extend(data);
    std::fs::write(path, f).unwrap();
}

fn chunk(out: &mut Vec<u8>, id: &[u8; 4], body: &[u8]) {
    out.extend(id);
    out.extend((body.len() as u64).to_be_bytes());
    out.extend(body);
    if body.len() % 2 == 1 {
        out.push(0);
    }
}

/// A `.dff` file (DSDIFF): the bytes of the channels interleaved one by one, first bit in bit 7.
/// `compressed` writes a file that says it is DST.
pub fn write_dff(path: &Path, sound: &[Vec<u8>], rate: u32, compressed: bool) {
    let channels = sound.len();
    let bytes = sound[0].len();
    let mut prop = b"SND ".to_vec();
    chunk(&mut prop, b"FS  ", &rate.to_be_bytes());
    let mut chnl = (channels as u16).to_be_bytes().to_vec();
    let ids: [&[u8; 4]; 6] = [b"SLFT", b"SRGT", b"MLFT", b"MRGT", b"LS  ", b"RS  "];
    for c in 0..channels {
        chnl.extend(if channels == 1 { b"C   " } else { ids[c % 6] });
    }
    chunk(&mut prop, b"CHNL", &chnl);
    let mut cmpr = (if compressed { b"DST " } else { b"DSD " }).to_vec();
    let name: &[u8] = if compressed {
        b"DST Encoded"
    } else {
        b"not compressed"
    };
    cmpr.push(name.len() as u8);
    cmpr.extend(name);
    chunk(&mut prop, b"CMPR", &cmpr);
    let mut body = b"DSD ".to_vec();
    chunk(&mut body, b"FVER", &0x0105_0000u32.to_be_bytes());
    chunk(&mut body, b"PROP", &prop);
    if compressed {
        chunk(&mut body, b"DST ", &[0u8; 32]);
    } else {
        let mut data = Vec::with_capacity(bytes * channels);
        for i in 0..bytes {
            for ch in sound {
                data.push(ch[i]);
            }
        }
        chunk(&mut body, b"DSD ", &data);
    }
    let mut f = Vec::new();
    chunk(&mut f, b"FRM8", &body);
    std::fs::write(path, f).unwrap();
}

/// The playing-order bytes of one channel that the device layout `bytes_per_word`/`little` carries,
/// taken back out of the frames the device received (`channels` words per frame).
pub fn unregroup(received: &[u8], channels: usize, word: usize, little: bool) -> Vec<Vec<u8>> {
    let mut out = vec![Vec::new(); channels];
    for frame in received.chunks_exact(word * channels) {
        for (c, w) in frame.chunks_exact(word).enumerate() {
            if little {
                out[c].extend(w.iter().rev());
            } else {
                out[c].extend(w.iter());
            }
        }
    }
    out
}

/// Takes the DSD bytes back out of DoP frames (24 bits of each sample: marker, then two DSD
/// bytes), checking that the marker alternates 0x05, 0xFA from `first_marker` without a break.
/// `sample_bytes` is 3 (24 in 3 bytes), or 4 with the 24 bits low (`high` false) or high (true).
/// Returns the channels' bytes and the marker the next frame would carry.
pub fn undop(
    received: &[u8],
    channels: usize,
    sample_bytes: usize,
    high: bool,
    first_marker: u8,
) -> (Vec<Vec<u8>>, u8) {
    let mut out = vec![Vec::new(); channels];
    let mut marker = first_marker;
    for (n, frame) in received.chunks_exact(sample_bytes * channels).enumerate() {
        for (c, s) in frame.chunks_exact(sample_bytes).enumerate() {
            let v = match (sample_bytes, high) {
                (3, _) => [s[0], s[1], s[2]],
                (4, false) => {
                    assert_eq!(s[3], 0, "the byte above the 24 bits is not zero");
                    [s[0], s[1], s[2]]
                }
                (4, true) => {
                    assert_eq!(s[0], 0, "the byte below the 24 bits is not zero");
                    [s[1], s[2], s[3]]
                }
                _ => unreachable!(),
            };
            assert_eq!(v[2], marker, "marker of frame {n}, channel {c}");
            out[c].push(v[1]);
            out[c].push(v[0]);
        }
        marker = if marker == 0x05 { 0xFA } else { 0x05 };
    }
    (out, marker)
}

/// Counts the bits of two sets of channels (`want` is what the test wrote), failing on a length
/// difference. Returns (bits compared, bits that differ).
pub fn compare(want: &[Vec<u8>], got: &[Vec<u8>]) -> (u64, u64) {
    assert_eq!(want.len(), got.len(), "the number of channels differs");
    let (mut n, mut d) = (0u64, 0u64);
    for (c, (w, g)) in want.iter().zip(got).enumerate() {
        assert_eq!(
            w.len(),
            g.len(),
            "channel {c}: the device received a different number of bytes"
        );
        n += w.len() as u64 * 8;
        d += w
            .iter()
            .zip(g)
            .map(|(a, b)| (a ^ b).count_ones() as u64)
            .sum::<u64>();
    }
    (n, d)
}

/// The sound as the device gets it at the end of a stream: filled up with DSD silence (0x69) so
/// that the last frame is whole, which is the only thing the crate ever adds.
pub fn padded(sound: &[Vec<u8>], group: usize) -> Vec<Vec<u8>> {
    sound
        .iter()
        .map(|c| {
            let mut v = c.clone();
            while v.len() % group != 0 {
                v.push(0x69);
            }
            v
        })
        .collect()
}

/// One track after the other, channel by channel.
pub fn joined(a: &[Vec<u8>], b: &[Vec<u8>]) -> Vec<Vec<u8>> {
    a.iter()
        .zip(b)
        .map(|(x, y)| [x.as_slice(), y.as_slice()].concat())
        .collect()
}

/// Writes a file of either kind, by its extension.
pub fn write_any(path: &Path, sound: &[Vec<u8>], rate: u32) {
    if path.extension().unwrap() == "dsf" {
        write_dsf(path, sound, rate, true);
    } else {
        write_dff(path, sound, rate, false);
    }
}
