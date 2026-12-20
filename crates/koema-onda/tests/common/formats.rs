//! Files of DSD and of PCM of any size that the tests write from bits they know (never a recording).
#![allow(dead_code)]

use std::path::Path;

/// a dropped or repeated byte (every position of every channel has its own value), and the padding
/// of a `.dsf` taken as sound (the last byte of each channel is never zero).
pub fn dsd_bits(channels: usize, bytes: usize, seed: u64) -> Vec<Vec<u8>> {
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

/// A `.dsf` of two channels at `rate` (the DSD rate), 8192 bytes of known bits per channel.
pub fn write_dsd(path: &Path, rate: u32) {
    write_dsf(path, &dsd_bits(2, 8192, u64::from(rate)), rate, true);
}

/// A WAV file of integer samples: `bits` of 16, 24 or 32, any channel count and rate, `frames` long, with
/// a slow pattern of values in every channel.
pub fn write_pcm(path: &Path, rate: u32, channels: u16, bits: u16, frames: u32) {
    let width = usize::from(bits / 8);
    let mut data: Vec<u8> = Vec::new();
    for frame in 0..frames {
        for channel in 0..u32::from(channels) {
            let value = ((frame * 37 + channel * 101) % 2000) as i32 - 1000;
            data.extend(&(value << (bits - 16)).to_le_bytes()[..width]);
        }
    }
    let block = channels * (bits / 8);
    let mut bytes = Vec::new();
    bytes.extend(b"RIFF");
    bytes.extend((36 + data.len() as u32).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16u32.to_le_bytes());
    bytes.extend(1u16.to_le_bytes());
    bytes.extend(channels.to_le_bytes());
    bytes.extend(rate.to_le_bytes());
    bytes.extend((rate * u32::from(block)).to_le_bytes());
    bytes.extend(block.to_le_bytes());
    bytes.extend(bits.to_le_bytes());
    bytes.extend(b"data");
    bytes.extend((data.len() as u32).to_le_bytes());
    bytes.extend(data);
    std::fs::write(path, bytes).unwrap();
}
