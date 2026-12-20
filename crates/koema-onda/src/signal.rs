//! What the exclusive mode says to the person: the Sinal in the control bar (which promise holds,
//! and the format of the file and of the device) and the plain words for a track the device does
//! not take.

use onda_exclusivo::{
    Agreement, Capabilities, DeviceFormat, DsdMode, FileFormat, Guarantee, Refusal, RefusalReason, Sample,
};

use crate::i18n::{fill, gettext, ngettext};

/// The Sinal: what is true of the sound right now.
#[derive(Debug, Clone, PartialEq)]
pub enum Signal {
    /// The device is not Onda's: the shared mode, or nothing playing. Nothing is promised.
    Off,
    /// The sound goes to the device as it is.
    On {
        guarantee: Guarantee,
        file: FileFormat,
        device: DeviceFormat,
        dsd: Option<DsdMode>,
        /// The device ran dry in this track: the promise did not hold all through it.
        broken: bool,
    },
}

/// The style class of the Sinal in the bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Off,
    BitPerfect,
    Direct,
}

impl Look {
    pub fn class(self) -> &'static str {
        match self {
            Look::Off => "sinal-apagado",
            Look::BitPerfect => "sinal-bit",
            Look::Direct => "sinal-direto",
        }
    }
}

impl Signal {
    pub fn started(file: FileFormat, agreement: &Agreement, guarantee: Guarantee) -> Signal {
        Signal::On {
            guarantee,
            file,
            device: agreement.device,
            dsd: agreement.dsd,
            broken: false,
        }
    }

    pub fn look(&self) -> Look {
        match self {
            Signal::Off => Look::Off,
            Signal::On { broken: true, .. } => Look::Direct,
            Signal::On {
                guarantee: Guarantee::BitPerfect,
                ..
            } => Look::BitPerfect,
            Signal::On {
                guarantee: Guarantee::Direct,
                ..
            } => Look::Direct,
        }
    }

    /// The name: "Bit a bit", "Direto", or what says the promise was broken for the track.
    pub fn name(&self) -> String {
        match self {
            Signal::Off => gettext("Modo compartilhado"),
            Signal::On { broken: true, .. } => gettext("Falhou nesta faixa"),
            Signal::On {
                guarantee: Guarantee::BitPerfect,
                ..
            } => gettext("Bit a bit"),
            Signal::On {
                guarantee: Guarantee::Direct,
                ..
            } => gettext("Direto"),
        }
    }

    /// The second line: the format of the file and, when it is another, the one of the device.
    pub fn format(&self) -> Option<String> {
        let Signal::On {
            file,
            device,
            dsd,
            broken,
            ..
        } = self
        else {
            return None;
        };
        if *broken {
            return Some(gettext("O aparelho ficou sem som: não foi bit a bit"));
        }
        let of_file = describe(file.sample, file.rate);
        let of_device = match (file.sample.is_dsd(), dsd) {
            // native DSD: the device takes the bits as they are, there is no other format to name
            (true, Some(DsdMode::Native(_))) => None,
            // the same bits at the same rate, in a container of another size, is the same sound
            _ if device.sample.bits() == file.sample.bits() && device.rate == file.rate => None,
            _ => Some(describe(device.sample, device.rate)),
        };
        Some(match of_device {
            // a file with loss is decoded to numbers that have no format of their own: only the device's is said
            Some(device) if file.sample.is_float() => device,
            Some(device) => fill(gettext("{} · no aparelho {}"), &[&of_file, &device]),
            None => of_file,
        })
    }

    /// The chip beside the format, for DSD: how the device takes it.
    pub fn chip(&self) -> Option<String> {
        match self {
            Signal::On {
                dsd: Some(DsdMode::Native(_)),
                broken: false,
                ..
            } => Some(gettext("DSD nativo")),
            Signal::On {
                dsd: Some(DsdMode::Dop),
                broken: false,
                ..
            } => Some(gettext("DoP")),
            _ => None,
        }
    }

    /// What the Sinal means, for the pointer and the screen reader.
    pub fn meaning(&self) -> String {
        match self {
            Signal::Off => gettext("Modo compartilhado: o som passa pela mistura do sistema."),
            Signal::On { broken: true, .. } => gettext(
                "O aparelho ficou sem som nesta faixa: ela não chegou ao aparelho do jeito que está no arquivo.",
            ),
            Signal::On {
                guarantee: Guarantee::BitPerfect,
                ..
            } => gettext("Bit a bit: cada amostra chega ao aparelho com o valor que tem no arquivo."),
            Signal::On {
                guarantee: Guarantee::Direct,
                ..
            } => gettext(
                "Direto: o som decodificado vai ao aparelho sem mistura nem ajuste; o arquivo tem perdas, então não há original para igualar.",
            ),
        }
    }
}

/// A rate in kHz as a person reads it: 44,1 kHz, 96 kHz (the comma is the language's own).
pub(crate) fn khz(rate: u32) -> String {
    let text = format!("{}", f64::from(rate) / 1000.0);
    text.replace('.', &gettext(","))
}

/// A sample format and rate: "24 bits · 96 kHz"; DSD by its name.
fn describe(sample: Sample, rate: u32) -> String {
    match sample {
        Sample::Dsd1 => {
            let multiple = rate / 44100;
            fill(gettext("DSD{}"), &[&multiple.to_string()])
        }
        other if other.bits() > 0 => fill(
            gettext("{} bits · {} kHz"),
            &[&other.bits().to_string(), &khz(rate)],
        ),
        // a device format of native DSD: the rate of its frames
        _ => fill(gettext("{} kHz"), &[&khz(rate)]),
    }
}

/// What a file has, for the question about the tracks a device does not take: "24 bits · 96 kHz · 2 canais".
pub fn describe_file(file: &FileFormat) -> String {
    fill(
        gettext("{} · {}"),
        &[&describe(file.sample, file.rate), &channels_text(file.channels)],
    )
}

/// What a device takes, in the same words: "até 24 bits · 192 kHz · 2 canais" (the most of each).
pub fn describe_device(caps: &Capabilities) -> String {
    let bits = caps
        .samples
        .iter()
        .map(|s| s.bits())
        .max()
        .filter(|&bits| bits > 0);
    let rate = caps.rates.iter().max();
    let channels = caps.channels.iter().max();
    match (bits, rate, channels) {
        (Some(bits), Some(rate), Some(channels)) => fill(
            gettext("até {} bits · {} kHz · {}"),
            &[&bits.to_string(), &khz(*rate), &channels_text(*channels)],
        ),
        _ => gettext("o aparelho não disse o que aceita"),
    }
}

fn channels_text(channels: u32) -> String {
    fill(
        ngettext("{} canal", "{} canais", channels),
        &[&channels.to_string()],
    )
}

/// Why the device does not take a track, in plain words: what the file has and what the device takes.
pub fn refusal_text(refusal: &Refusal) -> String {
    let file = &refusal.file;
    let device = &refusal.device;
    match refusal.reason {
        RefusalReason::Rate => match device.rates.iter().max() {
            Some(top) => fill(
                gettext("o arquivo é de {} kHz e o aparelho aceita até {} kHz"),
                &[&khz(file.rate), &khz(*top)],
            ),
            None => fill(
                gettext("o arquivo é de {} kHz e o aparelho não aceita essa taxa"),
                &[&khz(file.rate)],
            ),
        },
        RefusalReason::Channels => match device.channels.iter().max() {
            Some(top) => fill(
                gettext("o arquivo tem {} canais e o aparelho aceita até {}"),
                &[&file.channels.to_string(), &top.to_string()],
            ),
            None => fill(
                gettext("o arquivo tem {} canais e o aparelho não aceita essa quantidade"),
                &[&file.channels.to_string()],
            ),
        },
        RefusalReason::Sample => match device.samples.iter().map(|s| s.bits()).max() {
            Some(top) if top > 0 && file.sample.bits() > 0 => fill(
                gettext("o arquivo tem {} bits e o aparelho aceita até {} bits"),
                &[&file.sample.bits().to_string(), &top.to_string()],
            ),
            _ => gettext("o aparelho não aceita o formato do arquivo sem mudar as amostras"),
        },
        RefusalReason::Dsd => gettext("o arquivo é DSD e o aparelho não o recebe nativamente nem como DoP"),
    }
}
