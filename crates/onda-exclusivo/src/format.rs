//! The formats: what a file has, what a device accepts, and the agreement between them.

/// How one sample is stored. Integers are little endian; floats come from lossy decoders.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Sample {
    /// 16 bits.
    S16,
    /// 24 bits packed in 3 bytes.
    S24,
    /// 24 bits in the low part of a 4-byte word.
    S24In32,
    /// 32 bits.
    S32,
    /// 32-bit float.
    F32,
    /// 64-bit float.
    F64,
    /// One-bit DSD as a file holds it: only a file format has this sample. Its rate is the DSD
    /// rate, the bits per second of each channel (2822400 for DSD64).
    Dsd1,
    /// DSD in one of the layouts of the sound device: only a device format has this sample.
    Dsd(DsdLayout),
}

/// How a device takes DSD natively: the bits of each channel grouped in words of 1, 2 or 4 bytes,
/// the first bit played in the highest bit of the first byte played, then the words in this byte
/// order. Regrouping into one of these and the byte order change no bit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DsdLayout {
    U8,
    U16Le,
    U16Be,
    U32Le,
    U32Be,
}

impl DsdLayout {
    /// The order Onda prefers when a device declares several: the widest word first.
    pub const PREFERRED: [DsdLayout; 5] = [
        DsdLayout::U32Be,
        DsdLayout::U32Le,
        DsdLayout::U16Be,
        DsdLayout::U16Le,
        DsdLayout::U8,
    ];

    /// Bytes of each channel in a frame.
    pub fn bytes(self) -> usize {
        match self {
            DsdLayout::U8 => 1,
            DsdLayout::U16Le | DsdLayout::U16Be => 2,
            DsdLayout::U32Le | DsdLayout::U32Be => 4,
        }
    }

    pub fn little_endian(self) -> bool {
        matches!(self, DsdLayout::U16Le | DsdLayout::U32Le)
    }

    /// The rate of the device (frames per second) that carries this DSD rate in this layout.
    pub fn device_rate(self, dsd_rate: u32) -> Option<u32> {
        let bits = 8 * self.bytes() as u32;
        (dsd_rate % bits == 0).then_some(dsd_rate / bits)
    }
}

/// How a DSD track is handed to the device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DsdMode {
    /// The device takes DSD bits itself ("DSD nativo").
    Native(DsdLayout),
    /// Packed 16 bits per channel in 24-bit PCM frames, with the DoP markers ("DoP").
    Dop,
}

/// The DoP marker bytes, alternating frame by frame.
pub const DOP_MARKERS: [u8; 2] = [0x05, 0xFA];
/// The byte DSD plays when it has nothing to say (a tone-free pattern: not zeros).
pub const DSD_SILENCE: u8 = 0x69;

impl Sample {
    /// Bytes one sample takes.
    pub fn bytes(self) -> usize {
        match self {
            Sample::S16 => 2,
            Sample::S24 => 3,
            Sample::S24In32 | Sample::S32 | Sample::F32 => 4,
            Sample::F64 => 8,
            Sample::Dsd1 => 1,
            Sample::Dsd(l) => l.bytes(),
        }
    }

    /// Meaningful bits of an integer sample; 0 for a float.
    pub fn bits(self) -> u32 {
        match self {
            Sample::S16 => 16,
            Sample::S24 | Sample::S24In32 => 24,
            Sample::S32 => 32,
            Sample::F32 | Sample::F64 | Sample::Dsd1 | Sample::Dsd(_) => 0,
        }
    }

    pub fn is_float(self) -> bool {
        matches!(self, Sample::F32 | Sample::F64)
    }

    pub fn is_dsd(self) -> bool {
        matches!(self, Sample::Dsd1 | Sample::Dsd(_))
    }
}

/// What a file has once decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileFormat {
    pub sample: Sample,
    pub rate: u32,
    pub channels: u32,
}

/// What is written to the device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceFormat {
    pub sample: Sample,
    pub rate: u32,
    pub channels: u32,
}

impl DeviceFormat {
    pub fn frame_bytes(&self) -> usize {
        self.sample.bytes() * self.channels as usize
    }
}

/// What a device accepts (integer sample formats only).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub samples: Vec<Sample>,
    pub rates: Vec<u32>,
    pub channels: Vec<u32>,
    /// The DSD layouts the device takes natively.
    pub dsd: Vec<DsdLayout>,
}

/// Which promise holds for a track.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Guarantee {
    /// "Bit a bit": a file without loss, every sample with the value it has in the file.
    BitPerfect,
    /// "Direto": a file with loss; same path, but there are no original samples to be faithful to.
    Direct,
}

/// The way a file is written to a device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Agreement {
    pub device: DeviceFormat,
    /// Zero bits added below an integer sample to fill a wider device format.
    pub zero_fill_bits: u32,
    /// One channel in the file, sent equal to both channels of the device.
    pub mono_to_stereo: bool,
    /// A float from the decoder becomes an integer by plain rounding, saturating at the ends.
    pub float_to_int: bool,
    /// For DSD, how it is handed to the device; `None` for PCM.
    pub dsd: Option<DsdMode>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefusalReason {
    Rate,
    Channels,
    Sample,
    /// A DSD track: no native layout the device takes at a rate it has, and no DoP allowed
    /// or possible.
    Dsd,
}

/// A track the device cannot take as it is: what the file has and what the device accepts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub reason: RefusalReason,
    pub file: FileFormat,
    pub device: Capabilities,
}

/// Agrees a format with the device. Never changes the rate or drops a channel or a bit.
pub fn negotiate(
    file: FileFormat,
    caps: &Capabilities,
    lossless: bool,
) -> Result<(Agreement, Guarantee), Refusal> {
    let refuse = |reason| Refusal {
        reason,
        file,
        device: caps.clone(),
    };
    if file.sample.is_dsd() {
        // DSD is never turned into PCM: it has its own agreement.
        return Err(refuse(RefusalReason::Dsd));
    }
    if !caps.rates.contains(&file.rate) {
        return Err(refuse(RefusalReason::Rate));
    }
    let (channels, mono_to_stereo) = if caps.channels.contains(&file.channels) {
        (file.channels, false)
    } else if file.channels == 1 && caps.channels.contains(&2) {
        (2, true)
    } else {
        return Err(refuse(RefusalReason::Channels));
    };
    let (sample, float) = if file.sample.is_float() {
        // The largest integer size the device has.
        match caps
            .samples
            .iter()
            .copied()
            .filter(|s| !s.is_float())
            .max_by_key(|s| (s.bits(), s.bytes()))
        {
            Some(s) => (s, true),
            None => return Err(refuse(RefusalReason::Sample)),
        }
    } else if caps.samples.contains(&file.sample) {
        (file.sample, false)
    } else {
        // The same bits in another layout (24 in 3 bytes or in 32) changes no value; failing that,
        // the smallest wider integer format: the same value with zeros below it.
        let ints = || caps.samples.iter().copied().filter(|s| !s.is_float());
        let relaid = ints().find(|s| s.bits() == file.sample.bits());
        let wider = ints()
            .filter(|s| s.bits() > file.sample.bits())
            .min_by_key(|s| (s.bits(), s.bytes()));
        match relaid.or(wider) {
            Some(s) => (s, false),
            None => return Err(refuse(RefusalReason::Sample)),
        }
    };
    let zero_fill_bits = if float {
        0
    } else {
        sample.bits() - file.sample.bits()
    };
    let guarantee = if lossless && !file.sample.is_float() {
        Guarantee::BitPerfect
    } else {
        Guarantee::Direct
    };
    let device = DeviceFormat {
        sample,
        rate: file.rate,
        channels,
    };
    Ok((
        Agreement {
            device,
            zero_fill_bits,
            mono_to_stereo,
            float_to_int: float,
            dsd: None,
        },
        guarantee,
    ))
}

/// The one place that decides whether the device takes a file: the player asks it when a track's turn
/// comes, and a program that wants to know beforehand asks the same thing of the same answer.
pub fn judge(
    file: FileFormat,
    caps: &Capabilities,
    dop: bool,
    lossless: bool,
) -> Result<(Agreement, Guarantee), Refusal> {
    if file.sample.is_dsd() {
        negotiate_dsd(file, caps, dop).map(|a| (a, Guarantee::BitPerfect))
    } else {
        negotiate(file, caps, lossless)
    }
}

/// The rate the device is asked about for `file`: for DSD, the PCM rate DoP would use.
pub fn asked_rate(file: FileFormat) -> u32 {
    if file.sample.is_dsd() {
        file.rate / 16
    } else {
        file.rate
    }
}

/// Whether what a device said when asked about the rates in `asked` is enough to judge `file`: the
/// device lists the standard rates always, and any other only when it was asked about it (or its
/// neighbour, for DSD). Nothing is ever asked of a device to find out.
pub fn judged_by(file: FileFormat, asked: &[u32]) -> bool {
    let standard = |rate: u32| crate::device::probes_always(rate);
    let rate = asked_rate(file);
    if asked.contains(&rate) {
        return true;
    }
    if file.sample.is_dsd() {
        // native layouts take 2, 1 and a half of the rate of DoP
        [file.rate / 8, file.rate / 16, file.rate / 32]
            .into_iter()
            .all(standard)
    } else {
        standard(rate)
    }
}

/// Agrees a DSD track with the device: natively in the first layout the device declares (the
/// widest word first) whose rate it has, else as DoP when `dop` says this device takes it, else
/// refused. The bits are never changed, and DSD never becomes PCM sound.
pub fn negotiate_dsd(file: FileFormat, caps: &Capabilities, dop: bool) -> Result<Agreement, Refusal> {
    let refuse = || Refusal {
        reason: RefusalReason::Dsd,
        file,
        device: caps.clone(),
    };
    if file.sample != Sample::Dsd1 || !caps.channels.contains(&file.channels) {
        return Err(refuse());
    }
    let agreement = |sample, rate, mode| Agreement {
        device: DeviceFormat {
            sample,
            rate,
            channels: file.channels,
        },
        zero_fill_bits: 0,
        mono_to_stereo: false,
        float_to_int: false,
        dsd: Some(mode),
    };
    for layout in DsdLayout::PREFERRED {
        if let Some(rate) = layout.device_rate(file.rate) {
            if caps.dsd.contains(&layout) && caps.rates.contains(&rate) {
                return Ok(agreement(Sample::Dsd(layout), rate, DsdMode::Native(layout)));
            }
        }
    }
    // DoP carries 16 bits of each channel in 24 bits: only a format that keeps all 24 untouched
    // (the same ones, in the same order, as for 24-bit PCM; never 16 bits).
    if dop && file.rate % 16 == 0 && caps.rates.contains(&(file.rate / 16)) {
        let sample = [Sample::S24, Sample::S24In32, Sample::S32]
            .into_iter()
            .find(|s| caps.samples.contains(s));
        if let Some(sample) = sample {
            return Ok(agreement(sample, file.rate / 16, DsdMode::Dop));
        }
    }
    Err(refuse())
}

/// A float to an integer of `bits` bits: plain rounding (halves away from zero), saturating at the
/// ends so that a value above full scale never wraps. Not a number becomes zero.
pub fn float_to_int(x: f64, bits: u32) -> i32 {
    if x.is_nan() {
        return 0;
    }
    let full = (1u64 << (bits - 1)) as f64;
    (x * full).round().clamp(-full, full - 1.0) as i32
}

fn read_int(b: &[u8], s: Sample) -> i32 {
    match s {
        Sample::S16 => i16::from_le_bytes([b[0], b[1]]) as i32,
        Sample::S24 => (i32::from_le_bytes([0, b[0], b[1], b[2]])) >> 8,
        Sample::S24In32 => (i32::from_le_bytes([b[0], b[1], b[2], b[3]]) << 8) >> 8,
        _ => i32::from_le_bytes([b[0], b[1], b[2], b[3]]),
    }
}

fn write_int(out: &mut Vec<u8>, v: i32, s: Sample) {
    match s {
        Sample::S16 => out.extend_from_slice(&(v as i16).to_le_bytes()),
        Sample::S24 => out.extend_from_slice(&v.to_le_bytes()[..3]),
        _ => out.extend_from_slice(&v.to_le_bytes()),
    }
}

/// Turns interleaved frames of the file format into frames of the device format.
pub fn convert(input: &[u8], file: FileFormat, ag: &Agreement, out: &mut Vec<u8>) {
    let width = file.sample.bytes();
    let channels = file.channels as usize;
    for frame in input.chunks_exact(width * channels) {
        for sample in frame.chunks_exact(width) {
            let v = match file.sample {
                Sample::F32 => {
                    let x = f32::from_le_bytes([sample[0], sample[1], sample[2], sample[3]]);
                    float_to_int(x as f64, ag.device.sample.bits())
                }
                Sample::F64 => {
                    let x = f64::from_le_bytes(sample.try_into().unwrap());
                    float_to_int(x, ag.device.sample.bits())
                }
                s => read_int(sample, s) << ag.zero_fill_bits,
            };
            write_int(out, v, ag.device.sample);
            if ag.mono_to_stereo {
                write_int(out, v, ag.device.sample);
            }
        }
    }
}
