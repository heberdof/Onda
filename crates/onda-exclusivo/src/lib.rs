//! Onda's exclusive mode: the decoded sound written to the sound device as it is.
//!
//! GStreamer only decodes here (no converter, no resampler, no volume). This crate agrees the
//! format with the device and writes the samples itself, so that every sample reaches the device
//! with the value it has in the file. What cannot be kept is refused, never converted silently.
//!
//! The interface the program calls: [`Player::start`] takes an [`Output`] (the device, by name
//! through [`AlsaOutput`] or any other implementation of the trait) and the files to play in order;
//! it reports what happens as [`Event`] values and answers [`Player::pause`], [`Player::resume`],
//! [`Player::seek`], [`Player::stop`] and [`Player::position`].

mod decode;
mod device;
mod dsd;
mod format;
pub mod mixer;
mod player;
pub mod reserve;
mod seek;

pub use decode::{Decoder, Opening, decoder_elements, format_of_caps, hold_early_sound, init, open_only};
pub use device::{
    AlsaOutput, DeviceError, DeviceErrorKind, Kind, Listed, Output, Sink, Stopped, Written, card_by_id,
    card_of, hw_name, list_playback_devices,
};
pub use dsd::dsd_file_format;
pub use format::{
    Agreement, Capabilities, DOP_MARKERS, DSD_SILENCE, DeviceFormat, DsdLayout, DsdMode, FileFormat,
    Guarantee, Refusal, RefusalReason, Sample, asked_rate, float_to_int, judge, judged_by, negotiate,
    negotiate_dsd,
};
pub use player::{EndReason, Event, Options, Piece, Player, Position, Sought, Span, UNITS_PER_SECOND};
