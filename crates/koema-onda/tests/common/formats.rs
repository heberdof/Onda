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

/// Gives a `.dsf` written by `write_dsf` its tags: an ID3v2.3 block after the sound, named in the header.
pub fn tag_dsf(path: &Path, title: &str, artist: &str, album: &str) {
    let mut frames = Vec::new();
    for (id, text) in [(b"TIT2", title), (b"TPE1", artist), (b"TALB", album)] {
        frames.extend(id);
        frames.extend((text.len() as u32 + 1).to_be_bytes());
        frames.extend([0, 0, 3]); // no flags; the text is UTF-8
        frames.extend(text.as_bytes());
    }
    // the size of the block is written with seven bits to a byte
    let size = frames.len() as u32;
    let mut file = std::fs::read(path).unwrap();
    let at = file.len() as u64;
    file.extend(b"ID3\x03\0\0");
    file.extend([21, 14, 7, 0].map(|shift| (size >> shift) as u8 & 0x7F));
    file.extend(frames);
    let total = file.len() as u64;
    file[12..20].copy_from_slice(&total.to_le_bytes());
    file[20..28].copy_from_slice(&at.to_le_bytes());
    std::fs::write(path, file).unwrap();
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
pub fn write_dff(path: &Path, sound: &[Vec<u8>], rate: u32) {
    let channels = sound.len();
    let mut prop = b"SND ".to_vec();
    chunk(&mut prop, b"FS  ", &rate.to_be_bytes());
    let mut chnl = (channels as u16).to_be_bytes().to_vec();
    for id in [b"SLFT", b"SRGT"].iter().take(channels) {
        chnl.extend(*id);
    }
    chunk(&mut prop, b"CHNL", &chnl);
    let mut cmpr = b"DSD \x0enot compressed".to_vec();
    cmpr.push(0);
    chunk(&mut prop, b"CMPR", &cmpr);
    let mut body = b"DSD ".to_vec();
    chunk(&mut body, b"FVER", &0x0105_0000u32.to_be_bytes());
    chunk(&mut body, b"PROP", &prop);
    let data: Vec<u8> = (0..sound[0].len())
        .flat_map(|i| sound.iter().map(move |ch| ch[i]))
        .collect();
    chunk(&mut body, b"DSD ", &data);
    let mut file = Vec::new();
    chunk(&mut file, b"FRM8", &body);
    std::fs::write(path, file).unwrap();
}

/// Gives a `.dff` written by `write_dff` the title and artist of its own format (the `DIIN` chunk).
pub fn tag_dff(path: &Path, title: &str, artist: &str) {
    let mut info = Vec::new();
    for (id, text) in [(b"DIAR", artist), (b"DITI", title)] {
        let mut body = (text.len() as u32).to_be_bytes().to_vec();
        body.extend(text.as_bytes());
        chunk(&mut info, id, &body);
    }
    let mut file = std::fs::read(path).unwrap();
    chunk(&mut file, b"DIIN", &info);
    let size = file.len() as u64 - 12;
    file[4..12].copy_from_slice(&size.to_be_bytes());
    std::fs::write(path, file).unwrap();
}
