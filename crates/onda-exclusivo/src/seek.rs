//! Landing exactly on a frame after a seek. A demuxer or a decoder may only be able to start at a
//! block boundary, a little before the frame asked. This code drops what comes before the frame,
//! so that the first byte handed on is the one asked for: nothing is made up, nothing is repeated.

use gstreamer as gst;

/// Whether the source of the pipeline can be moved in time at all (a pipe cannot). It only asks.
pub(crate) fn seekable(pipeline: &gst::Pipeline) -> bool {
    use gstreamer::prelude::*;
    let mut query = gst::query::Seeking::new(gst::Format::Time);
    pipeline.query(&mut query) && query.result().0
}

/// The time of a frame, rounded up so that a decoder that turns it back into a frame gets that
/// frame and not the one before.
pub(crate) fn time_of(frame: u64, rate: u64) -> gst::ClockTime {
    let ns = (frame as u128 * 1_000_000_000).div_ceil(rate.max(1) as u128);
    gst::ClockTime::from_nseconds(ns.min(u64::MAX as u128 - 1) as u64)
}

/// The frame a time falls on, to the nearest.
pub(crate) fn frame_of(time: gst::ClockTime, rate: u64) -> u64 {
    ((time.nseconds() as u128 * rate as u128 + 500_000_000) / 1_000_000_000) as u64
}

/// What to do with a piece of sound that follows a seek.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Landing {
    /// Hand this on: it starts at the frame asked for.
    Chunk(Vec<u8>),
    /// Everything in it came before the frame asked: read on.
    Before,
    /// The reader landed after the frame asked: go back to the start and read from there.
    Rewind,
}

/// The state between a seek and the frame asked for.
#[derive(Debug, Default)]
pub(crate) struct Seeking {
    target: Option<u64>,
    /// The frame of the first sample of the next piece, once it is known.
    cursor: Option<u64>,
}

impl Seeking {
    /// A seek to `frame` was made: the next pieces are filtered until it is reached.
    pub(crate) fn to(frame: u64) -> Seeking {
        Seeking {
            target: Some(frame),
            cursor: None,
        }
    }

    /// The reader went back to the start of the file: the next piece starts at frame 0.
    pub(crate) fn from_start(&mut self) {
        self.cursor = Some(0);
    }

    /// `at` is the frame the piece starts at, if the reader says; `frame_bytes` the size of a frame.
    pub(crate) fn filter(
        &mut self,
        at: Option<u64>,
        mut bytes: Vec<u8>,
        frame_bytes: usize,
    ) -> Result<Landing, String> {
        let Some(target) = self.target else {
            return Ok(Landing::Chunk(bytes));
        };
        let start = self
            .cursor
            .or(at)
            .ok_or("the reader does not say where it landed")?;
        if start > target {
            return Ok(Landing::Rewind);
        }
        let frames = (bytes.len() / frame_bytes) as u64;
        if start + frames <= target {
            self.cursor = Some(start + frames);
            return Ok(Landing::Before);
        }
        bytes.drain(..((target - start) as usize * frame_bytes));
        self.target = None;
        self.cursor = None;
        Ok(Landing::Chunk(bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_goes_to_a_time_and_back() {
        for rate in [44_100u64, 48_000, 96_000, 192_000, 352_800] {
            for frame in [0u64, 1, 2, 3, 999, 44_101, 7_777_777] {
                assert_eq!(frame_of(time_of(frame, rate), rate), frame, "{frame} at {rate}");
            }
        }
    }

    #[test]
    fn what_comes_before_the_frame_is_dropped_and_the_rest_is_kept() {
        let bytes: Vec<u8> = (0..20).collect(); // 10 frames of 2 bytes
        let mut s = Seeking::to(13);
        assert_eq!(s.filter(Some(0), bytes.clone(), 2), Ok(Landing::Before));
        // the next piece starts at frame 10 by the count, whatever the reader says
        assert_eq!(
            s.filter(Some(99), bytes.clone(), 2),
            Ok(Landing::Chunk(bytes[6..].to_vec()))
        );
        assert_eq!(s.filter(None, bytes.clone(), 2), Ok(Landing::Chunk(bytes)));
    }

    #[test]
    fn a_landing_after_the_frame_asks_for_the_start() {
        let mut s = Seeking::to(5);
        assert_eq!(s.filter(Some(8), vec![0; 4], 2), Ok(Landing::Rewind));
        s.from_start();
        assert_eq!(s.filter(None, vec![0; 8], 2), Ok(Landing::Before));
        assert_eq!(
            s.filter(None, vec![1, 2, 3, 4, 5, 6, 7, 8], 2),
            Ok(Landing::Chunk(vec![3, 4, 5, 6, 7, 8]))
        );
    }

    #[test]
    fn a_reader_that_does_not_say_where_it_landed_is_an_error() {
        assert!(Seeking::to(5).filter(None, vec![0; 4], 2).is_err());
    }
}
