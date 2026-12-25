//! Soft light worked out pixel by pixel. A slow gradient in dark tones climbs one step of the screen's
//! 256 every twenty pixels or so, and each step shows as a ring. The graphics card rounds its gradients
//! with nothing to hide the steps; here each colour is worked out exactly and a fixed pinch of noise, a
//! step at most either way, is added before it is rounded: the steps dissolve and the eye sees the
//! gradient smooth.

/// How much light is left at `t` of the way from the heart to the edge: a curve with no corner anywhere,
/// flat at the heart and flat where it meets the dark.
pub fn falloff(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

/// A fixed noise for a pixel and a channel, from -1 to 1 steps, most often near 0 (the sum of two even
/// draws): the same at each drawing, so it never shimmers.
fn noise(x: u32, y: u32, channel: u32) -> f32 {
    let draw = |salt: u32| {
        let mut h = x
            .wrapping_mul(0x27d4_eb2d)
            .wrapping_add(y.wrapping_mul(0x1656_67b1))
            .wrapping_add(channel.wrapping_mul(0x9e37_79b9))
            .wrapping_add(salt);
        h ^= h >> 15;
        h = h.wrapping_mul(0x85eb_ca6b);
        h ^= h >> 13;
        h = h.wrapping_mul(0xc2b2_ae35);
        h ^= h >> 16;
        h as f32 / u32::MAX as f32
    };
    draw(0x68e3_1da4) - draw(0xb529_7a4d)
}

/// The side of the square of noise laid over and over: wide enough that the eye finds no pattern in it.
const TILE: u32 = 128;

/// The noise of each pixel of the square and each channel, worked out once.
fn tile() -> &'static [[f32; 4]] {
    static TILE_OF_NOISE: std::sync::OnceLock<Vec<[f32; 4]>> = std::sync::OnceLock::new();
    TILE_OF_NOISE.get_or_init(|| {
        (0..TILE * TILE)
            .map(|i| std::array::from_fn(|channel| noise(i % TILE, i / TILE, channel as u32)))
            .collect()
    })
}

/// A value from 0 to 1 rounded to a byte with the noise of its pixel.
fn round(value: f32, x: u32, y: u32, channel: u32) -> u8 {
    let n = tile()[((y % TILE) * TILE + x % TILE) as usize][channel as usize];
    (value * 255.0 + n).round().clamp(0.0, 255.0) as u8
}

/// One light of the sky, in pixels: its heart, how far it reaches across and down, and its colour.
#[derive(Clone, Copy)]
pub struct Light {
    pub x: f32,
    pub y: f32,
    pub across: f32,
    pub down: f32,
    pub colour: (f32, f32, f32),
}

/// The sky, `width` by `height` pixels, opaque, three bytes a pixel (red, green, blue): `background`
/// with each light laid over it, at `strength` at its heart.
pub fn sky(
    width: usize,
    height: usize,
    background: (f32, f32, f32),
    lights: &[Light],
    strength: f32,
) -> Vec<u8> {
    let noise = tile();
    let mut bytes = vec![0u8; width * height * 3];
    for (y, line) in bytes.chunks_exact_mut(width * 3).enumerate() {
        let fy = y as f32 + 0.5;
        let noise_line = &noise[(y % TILE as usize) * TILE as usize..][..TILE as usize];
        for (x, pixel) in line.chunks_exact_mut(3).enumerate() {
            let fx = x as f32 + 0.5;
            let (mut r, mut g, mut b) = background;
            for light in lights {
                let dx = (fx - light.x) / light.across;
                let dy = (fy - light.y) / light.down;
                let reach = dx * dx + dy * dy;
                if reach < 1.0 {
                    let a = strength * falloff(reach.sqrt());
                    r += (light.colour.0 - r) * a;
                    g += (light.colour.1 - g) * a;
                    b += (light.colour.2 - b) * a;
                }
            }
            let n = noise_line[x % TILE as usize];
            let byte = |v: f32, n: f32| (v * 255.0 + n).round().clamp(0.0, 255.0) as u8;
            pixel.copy_from_slice(&[byte(r, n[0]), byte(g, n[1]), byte(b, n[2])]);
        }
    }
    bytes
}

/// A round glow `2 * radius` pixels wide in `colour`, `strength` at its heart, for cairo: four bytes a
/// pixel, premultiplied, in the order of a 32-bit native word (blue, green, red, alpha on this machine).
pub fn glow(radius: usize, colour: (f32, f32, f32), strength: f32) -> Vec<u8> {
    let side = radius * 2;
    let mut bytes = Vec::with_capacity(side * side * 4);
    for y in 0..side {
        for x in 0..side {
            let dx = (x as f32 + 0.5 - radius as f32) / radius as f32;
            let dy = (y as f32 + 0.5 - radius as f32) / radius as f32;
            let a = strength * falloff((dx * dx + dy * dy).sqrt());
            let (px, py) = (x as u32, y as u32);
            // one noise for the alpha and the colours, so that the colour never passes its alpha
            let alpha = round(a, px, py, 3);
            let scale = f32::from(alpha) / 255.0;
            let channel = |c: f32| (c * scale * 255.0).round().min(f32::from(alpha)) as u8;
            let word = u32::from_be_bytes([alpha, channel(colour.0), channel(colour.1), channel(colour.2)]);
            bytes.extend_from_slice(&word.to_ne_bytes());
        }
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_light_falls_with_no_corner_from_its_heart_to_nothing() {
        assert_eq!(falloff(0.0), 1.0);
        assert_eq!(falloff(1.0), 0.0);
        let steps: Vec<f32> = (0..=100).map(|i| falloff(i as f32 / 100.0)).collect();
        assert!(steps.windows(2).all(|p| p[1] <= p[0]), "it only falls");
        let fall = |i: usize| steps[i] - steps[i + 1];
        assert!(fall(0) < fall(50) / 20.0 && fall(99) < fall(50) / 20.0);
    }

    #[test]
    fn a_tone_between_two_steps_comes_out_right_on_average() {
        // a band is a stretch where a tone between two of the screen's steps is rounded the same way at
        // every pixel: here 52.3 would be 52 everywhere; with the noise, 30 pixels in 100 take 53
        let level = 52.3 / 255.0;
        let line = sky(400, 4, (level, level, level), &[], 0.0);
        let reds: Vec<f32> = line.chunks(3).map(|p| f32::from(p[0])).collect();
        let mean = reds.iter().sum::<f32>() / reds.len() as f32;
        assert!((mean - 52.3).abs() < 0.08, "{mean}");
        assert!(
            reds.iter().all(|&v| (51.0..=54.0).contains(&v)),
            "the noise is a step at most"
        );
    }

    #[test]
    fn the_noise_is_at_most_a_step_and_centred() {
        let draws: Vec<f32> = (0..10_000).map(|i| noise(i % 100, i / 100, 0)).collect();
        assert!(draws.iter().all(|n| (-1.0..=1.0).contains(n)));
        let mean = draws.iter().sum::<f32>() / draws.len() as f32;
        assert!(mean.abs() < 0.02, "{mean}");
    }

    #[test]
    fn the_glow_is_premultiplied_and_fades_to_nothing_at_its_edge() {
        let bytes = glow(40, (0.4, 0.7, 1.0), 0.14);
        let words: Vec<[u8; 4]> = bytes
            .chunks(4)
            .map(|p| u32::from_ne_bytes([p[0], p[1], p[2], p[3]]).to_be_bytes())
            .collect();
        assert!(words.iter().all(|[a, r, g, b]| r <= a && g <= a && b <= a));
        assert!(words[0][0] <= 1, "the corner is dark");
        assert!(words[40 * 80 + 40][0] >= 30, "the heart is lit");
    }
}
