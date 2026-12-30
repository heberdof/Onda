//! A track in the Fila, and the Fila itself: the list the player goes through, and where it is.

use std::path::{Path, PathBuf};

/// What Onda knows about a file that may play.
#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    /// Told apart from the others in the Fila for as long as the program runs (the Fila gives it).
    pub id: u64,
    pub path: PathBuf,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// In nanoseconds, once known.
    pub duration: Option<u64>,
    /// A copy of the cover in Onda's own cache folder, when the file or its folder has one.
    pub cover: Option<PathBuf>,
    /// The words of the song with their times, as the `.lrc` file beside it has them.
    pub lyrics: Option<std::sync::Arc<str>>,
    /// What the codec and the stream are, for the screen ("FLAC · 44,1 kHz").
    pub format: String,
    /// Why this track does not play, once it has been tried.
    pub problem: Option<String>,
    /// What kind of failure `problem` is, once the reader has looked into it (the window says it in plain words).
    pub failure: Option<crate::failure::Failure>,
    /// Whether its file stops before its end: it plays what there is of it.
    pub cut: bool,
    /// Whether `problem` is only the exclusive mode's, which could not read the file its own way: it is
    /// forgotten when that mode is turned off, because the shared mode may play the file.
    pub only_exclusive: bool,
    /// Why the exclusive mode's device does not take it, once it has been tried there. The shared mode
    /// plays it all the same, so this does not make it skip like `problem` does.
    pub refusal: Option<String>,
    /// What the sound in the file is (sample, rate, channels), as the exclusive mode reads it, once
    /// the file has been read: what the device is compared with beforehand.
    pub sound: Option<onda_exclusivo::FileFormat>,
    /// Whether it has a picture: the name says so until the file has been read, then the file does.
    pub video: bool,
    /// Whether the file has been read (what it is, or why it does not play). Until then `video` is
    /// only a guess from the name.
    pub read: bool,
    /// Whether the library gave it: its tags and length are known, and the file is read (for the cover and the words)
    /// only when the track plays or is on the screen.
    pub of_library: bool,
    /// The stretch of the file this track is, when it is one song of a cue sheet (the title, the artist
    /// and the length are then the sheet's, not the file's).
    pub cue: Option<onda_exclusivo::Span>,
}

/// A time in 75ths of a second as nanoseconds, to the nearest.
pub fn nanos_of(units: u64) -> u64 {
    ((u128::from(units) * 1_000_000_000 * 2 + u128::from(onda_exclusivo::UNITS_PER_SECOND))
        / (2 * u128::from(onda_exclusivo::UNITS_PER_SECOND))) as u64
}

/// Less sound than this (in nanoseconds) is none: it is what rounding a time to a frame may leave.
pub const NOTHING: u64 = 1_000_000;

impl Track {
    /// Whether it plays where the device decides: no problem with it, and not refused (a video never is).
    pub(crate) fn is_taken(&self) -> bool {
        self.problem.is_none() && (self.refusal.is_none() || self.video)
    }

    /// A track known only by its file: the title is the file's name until the tags are read.
    pub fn from_path(path: &Path) -> Self {
        let title = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
        Self {
            id: 0,
            path: path.to_owned(),
            title,
            artist: String::new(),
            album: String::new(),
            duration: None,
            cover: None,
            lyrics: None,
            format: String::new(),
            problem: None,
            failure: None,
            cut: false,
            only_exclusive: false,
            refusal: None,
            sound: None,
            video: crate::scan::is_video(path),
            read: false,
            of_library: false,
            cue: None,
        }
    }

    /// Where the track starts in its file, in nanoseconds (0 unless it is a song of a cue sheet).
    pub fn start_nanos(&self) -> u64 {
        self.cue.map_or(0, |span| nanos_of(span.from))
    }

    /// Where the track ends in its file, when that is before the end of the file.
    pub fn end_nanos(&self) -> Option<u64> {
        self.cue.and_then(|span| span.to).map(nanos_of)
    }

    /// The file of this song of a cue sheet turned out to hold `length` nanoseconds of sound: the song is
    /// no longer than what is left of it from its start, and does not play when nothing is left.
    pub fn fit(&mut self, length: u64) {
        let start = self.start_nanos();
        if start + NOTHING >= length {
            self.duration = None;
            self.problem = Some("the song starts after the end of the sound".to_owned());
            self.failure = Some(crate::failure::Failure::PastEnd);
        } else {
            self.duration = Some(self.end_nanos().map_or(length, |end| end.min(length)) - start);
        }
    }

    /// Whether some of its sound is missing from a file cut after `left` nanoseconds. A song of a cue sheet that ends
    /// before that has all of it.
    pub fn loses_to(&self, left: u64) -> bool {
        self.end_nanos().is_none_or(|end| end > left + NOTHING)
    }

    /// Whether `next` goes on in the same file from where this track ends: the two are songs of one
    /// sheet that follow each other, so the sound need not stop between them.
    pub fn continues_into(&self, next: &Track) -> bool {
        self.path == next.path && matches!((self.cue, next.cue), (Some(a), Some(b)) if a.to == Some(b.from))
    }

    /// Its file is not there, and `why` is what the system said of it: it does not play, and there is nothing to read.
    pub fn lose(&mut self, why: &str) {
        self.problem = Some(why.to_owned());
        self.failure = Some(crate::failure::Failure::Missing);
        self.read = true;
    }

    /// The `file://` address GStreamer and MPRIS take.
    pub fn uri(&self) -> String {
        glib::filename_to_uri(&self.path, None)
            .map(|uri| uri.to_string())
            .unwrap_or_default()
    }
}

/// What happens when the last track of the Fila ends, or a track ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Repeat {
    /// Nothing: the Fila ends after its last track.
    #[default]
    Off,
    /// The Fila starts again after its last track.
    Queue,
    /// The track starts again.
    Track,
}

impl Repeat {
    /// The state a click on the button leads to: off, the Fila, the track, off...
    pub fn cycled(self) -> Self {
        match self {
            Repeat::Off => Repeat::Queue,
            Repeat::Queue => Repeat::Track,
            Repeat::Track => Repeat::Off,
        }
    }
}

/// The tracks, in order, and the one that is current (the one playing, paused, or the next to play).
#[derive(Debug)]
pub struct Queue {
    pub tracks: Vec<Track>,
    pub current: Option<usize>,
    next_id: u64,
    pub repeat: Repeat,
    /// With the shuffle on, the order the tracks play in: every track once. The order of `tracks`,
    /// which the Fila shows, never changes.
    order: Vec<usize>,
    shuffled: bool,
    seed: u64,
}

impl Default for Queue {
    fn default() -> Self {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0x9e37_79b9, |time| time.as_nanos() as u64);
        Self {
            tracks: Vec::new(),
            current: None,
            next_id: 0,
            repeat: Repeat::Off,
            order: Vec::new(),
            shuffled: false,
            seed: seed | 1,
        }
    }
}

/// How many tracks the exclusive player is handed at most in one go (see [`Queue::run_from`]).
pub const RUN_LIMIT: usize = 64;

impl Queue {
    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
    }

    /// Puts `track` at the end, with a number of its own, and says where it went.
    pub fn push(&mut self, track: Track) -> usize {
        self.push_after(track, self.current)
    }

    /// The same, when what comes next was chosen already up to `chosen`: with the shuffle on it is drawn after that one.
    pub fn push_after(&mut self, mut track: Track, chosen: Option<usize>) -> usize {
        self.next_id += 1;
        track.id = self.next_id;
        self.tracks.push(track);
        let at = self.tracks.len() - 1;
        if self.shuffled {
            // a track that comes while the shuffle is on is drawn into what has not played yet
            let from = chosen
                .and_then(|c| self.position_in_order(c))
                .map_or(0, |p| p + 1);
            let place = from + self.draw(self.order.len() - from + 1);
            self.order.insert(place, at);
        }
        at
    }

    /// Forgets the tracks; the repeat and the shuffle are the person's and stay.
    pub fn reset(&mut self) {
        self.tracks.clear();
        self.current = None;
        self.order.clear();
    }

    pub fn shuffled(&self) -> bool {
        self.shuffled
    }

    /// A number from 0 to `below` (exclusive), from a small generator of the queue's own.
    fn draw(&mut self, below: usize) -> usize {
        // xorshift: the order only needs to be unpredictable to the ear, not to an attacker
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        (self.seed % below as u64) as usize
    }

    /// Hands the generator a seed, so that a test knows the order that is drawn.
    pub fn seed(&mut self, seed: u64) {
        self.seed = seed | 1;
    }

    /// Turns the shuffle on (a new draw: the current track first, the others in a random order, each
    /// once) or off (the Fila goes on in its own order from the track playing).
    pub fn set_shuffle(&mut self, on: bool) {
        self.set_shuffle_after(on, &[]);
    }

    /// The same, when what comes next was chosen already, up to the last of `chosen`: they play first, and the others
    /// are drawn after them.
    pub fn set_shuffle_after(&mut self, on: bool, chosen: &[usize]) {
        self.shuffled = on;
        self.order.clear();
        if !on {
            return;
        }
        for &at in self.current.iter().chain(chosen) {
            if !self.order.contains(&at) {
                self.order.push(at);
            }
        }
        let mut rest: Vec<usize> = (0..self.tracks.len())
            .filter(|at| !self.order.contains(at))
            .collect();
        for at in (1..rest.len()).rev() {
            let other = self.draw(at + 1);
            rest.swap(at, other);
        }
        self.order.extend(rest);
    }

    /// With the shuffle on, plays in `order`, when that is an order of all the tracks; another changes nothing.
    pub fn set_order(&mut self, order: Vec<usize>) {
        let mut each = order.clone();
        each.sort_unstable();
        if self.shuffled && each.into_iter().eq(0..self.tracks.len()) {
            self.order = order;
        }
    }

    /// The drawn order; empty with the shuffle off.
    pub fn drawn_order(&self) -> &[usize] {
        &self.order
    }

    fn position_in_order(&self, index: usize) -> Option<usize> {
        self.order.iter().position(|&at| at == index)
    }

    /// The tracks in the order they play in: the Fila's own, or the drawn one.
    fn play_order(&self) -> Vec<usize> {
        if self.shuffled {
            self.order.clone()
        } else {
            (0..self.tracks.len()).collect()
        }
    }

    /// The first track in the play order that has not failed.
    pub fn first_in_order(&self) -> Option<usize> {
        self.play_order()
            .into_iter()
            .find(|&at| self.tracks[at].problem.is_none())
    }

    /// The track that plays after `index` when the person asks for the next one: the following one in
    /// the play order that has not failed; after the last, the first when the Fila repeats.
    pub fn following(&self, index: usize) -> Option<usize> {
        self.following_that(index, |track| track.problem.is_none())
    }

    /// The first one after `index`, in the same way, that is one of the `wanted`.
    pub fn following_that(&self, index: usize, wanted: impl Fn(&Track) -> bool) -> Option<usize> {
        let order = self.play_order();
        let at = order.iter().position(|&track| track == index)?;
        let wrap = (self.repeat == Repeat::Queue).then(|| order[..=at].iter().copied());
        order[at + 1..]
            .iter()
            .copied()
            .chain(wrap.into_iter().flatten())
            .find(|&track| wanted(&self.tracks[track]))
    }

    /// The track that plays after `index` when it ends by itself: the same one when it repeats.
    pub fn after_end(&self, index: usize) -> Option<usize> {
        if self.repeat == Repeat::Track
            && self
                .tracks
                .get(index)
                .is_some_and(|track| track.problem.is_none())
        {
            return Some(index);
        }
        self.following(index)
    }

    /// The track before `index` in the play order that has not failed.
    pub fn before(&self, index: usize) -> Option<usize> {
        self.before_that(index, |track| track.problem.is_none())
    }

    /// The first one before `index`, in the same way, that is one of the `wanted`.
    pub fn before_that(&self, index: usize, wanted: impl Fn(&Track) -> bool) -> Option<usize> {
        let order = self.play_order();
        let at = order.iter().position(|&track| track == index)?;
        order[..at]
            .iter()
            .rev()
            .copied()
            .find(|&track| wanted(&self.tracks[track]))
    }

    /// What the exclusive player is handed when it starts at `index`: the tracks that follow in the
    /// play order, as many as one go takes ([`RUN_LIMIT`]), going round again when the Fila repeats
    /// (and the same track again and again when it is the track that repeats), so that the joint with
    /// no gap holds for all of them. `take` says, for each track in turn, whether it goes in.
    pub fn run_from(&self, index: usize, mut take: impl FnMut(&Track) -> Take) -> Vec<usize> {
        let mut run = Vec::new();
        let order = self.play_order();
        let Some(start) = order.iter().position(|&track| track == index) else {
            return run;
        };
        let cycle: Vec<usize> = match self.repeat {
            Repeat::Track => vec![index],
            Repeat::Queue => order[start..]
                .iter()
                .chain(order[..start].iter())
                .copied()
                .collect(),
            Repeat::Off => order[start..].to_vec(),
        };
        let rounds = if self.repeat == Repeat::Off { 1 } else { RUN_LIMIT };
        'rounds: for _ in 0..rounds {
            for &at in &cycle {
                match take(&self.tracks[at]) {
                    Take::Yes => run.push(at),
                    Take::Skip => {}
                    Take::Stop => break 'rounds,
                }
                if run.len() >= RUN_LIMIT {
                    break 'rounds;
                }
            }
            if run.is_empty() {
                break;
            }
        }
        run
    }

    pub fn position_of(&self, id: u64) -> Option<usize> {
        self.tracks.iter().position(|track| track.id == id)
    }

    /// The first track after `index` that has not failed.
    pub fn next_playable(&self, index: usize) -> Option<usize> {
        (index + 1..self.tracks.len()).find(|&at| self.tracks[at].problem.is_none())
    }

    /// The last track before `index` that has not failed.
    pub fn previous_playable(&self, index: usize) -> Option<usize> {
        (0..index).rev().find(|&at| self.tracks[at].problem.is_none())
    }

    /// The first track that has not failed.
    pub fn first_playable(&self) -> Option<usize> {
        self.tracks.iter().position(|track| track.problem.is_none())
    }

    pub fn current_track(&self) -> Option<&Track> {
        self.tracks.get(self.current?)
    }

    /// The sum of the durations that are known.
    pub fn total_duration(&self) -> u64 {
        self.tracks.iter().filter_map(|track| track.duration).sum()
    }
}

/// What the list handed to the exclusive player does with a track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Take {
    Yes,
    /// Left out, the list goes on.
    Skip,
    /// The list ends here.
    Stop,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queue(problems: &[bool]) -> Queue {
        let tracks = problems
            .iter()
            .enumerate()
            .map(|(at, &bad)| {
                let mut track = Track::from_path(Path::new(&format!("/music/{at}.flac")));
                track.problem = bad.then(|| "broken".to_owned());
                track
            })
            .collect();
        Queue {
            tracks,
            ..Queue::default()
        }
    }

    #[test]
    fn neighbours_skip_the_tracks_that_failed() {
        let queue = queue(&[false, true, true, false, false]);
        assert_eq!(queue.next_playable(0), Some(3));
        assert_eq!(queue.next_playable(4), None);
        assert_eq!(queue.previous_playable(3), Some(0));
        assert_eq!(queue.previous_playable(0), None);
        assert_eq!(queue.first_playable(), Some(0));
    }

    fn plain(count: usize) -> Queue {
        queue(&vec![false; count])
    }

    #[test]
    fn the_shuffle_plays_every_track_once_and_never_changes_the_fila() {
        let mut queue = plain(8);
        queue.seed(7);
        queue.current = Some(3);
        let shown: Vec<_> = queue.tracks.iter().map(|t| t.path.clone()).collect();
        queue.set_shuffle(true);
        let mut played = vec![3];
        while let Some(next) = queue.following(*played.last().unwrap()) {
            played.push(next);
        }
        assert_eq!(played.len(), 8, "every track once");
        let mut sorted = played.clone();
        sorted.sort();
        assert_eq!(sorted, (0..8).collect::<Vec<_>>());
        assert_ne!(
            played,
            vec![3, 4, 5, 6, 7, 0, 1, 2],
            "drawn, not the Fila's own order"
        );
        assert_eq!(
            shown,
            queue.tracks.iter().map(|t| t.path.clone()).collect::<Vec<_>>()
        );
        // going back follows the drawn order too
        assert_eq!(queue.before(played[2]), Some(played[1]));
        // turned off, the Fila goes on in its own order from the track playing
        queue.set_shuffle(false);
        assert_eq!(queue.following(3), Some(4));
        assert_eq!(queue.before(3), Some(2));
    }

    #[test]
    fn what_was_chosen_already_plays_first_when_the_shuffle_is_turned_on() {
        let mut queue = plain(8);
        queue.current = Some(3);
        // the one playing is among them when it repeats
        queue.set_shuffle_after(true, &[3, 4, 5]);
        let order = queue.play_order();
        assert_eq!(order[..3], [3, 4, 5]);
        let mut all = order;
        all.sort();
        assert_eq!(all, (0..8).collect::<Vec<_>>(), "each once");
    }

    #[test]
    fn a_track_that_comes_while_the_shuffle_is_on_is_drawn_into_what_has_not_played() {
        let mut queue = plain(4);
        queue.current = Some(1);
        queue.set_shuffle(true);
        let new = queue.push(Track::from_path(Path::new("/music/new.flac")));
        let mut seen = vec![1];
        while let Some(next) = queue.following(*seen.last().unwrap()) {
            seen.push(next);
        }
        assert_eq!(seen.len(), 5);
        assert!(seen.contains(&new));
        assert_eq!(seen[0], 1, "what was playing stays first");
    }

    #[test]
    fn repeating_the_fila_goes_round_the_track_goes_again_and_off_ends() {
        let mut queue = queue(&[false, false, true]);
        assert_eq!(queue.following(1), None);
        assert_eq!(queue.after_end(1), None);
        queue.repeat = Repeat::Queue;
        assert_eq!(
            queue.following(1),
            Some(0),
            "the track that failed is skipped on the way round"
        );
        queue.repeat = Repeat::Track;
        assert_eq!(queue.after_end(1), Some(1));
        assert_eq!(queue.following(0), Some(1), "next still goes to the next track");
        assert_eq!(queue.after_end(2), None, "a track that failed never repeats");
        let mut all_failed = super::tests::queue(&[true, true]);
        all_failed.repeat = Repeat::Queue;
        assert_eq!(
            all_failed.following(0),
            None,
            "going round never loops on tracks that fail"
        );
    }

    #[test]
    fn what_the_exclusive_player_is_handed_follows_the_order_and_the_repeat() {
        let mut queue = plain(3);
        let all = |_: &Track| Take::Yes;
        assert_eq!(queue.run_from(1, all), vec![1, 2]);
        queue.repeat = Repeat::Track;
        assert_eq!(queue.run_from(1, all), vec![1; RUN_LIMIT]);
        queue.repeat = Repeat::Queue;
        let run = queue.run_from(1, all);
        assert_eq!(&run[..5], &[1, 2, 0, 1, 2]);
        assert_eq!(run.len(), RUN_LIMIT);
        queue.repeat = Repeat::Off;
        queue.current = Some(1);
        queue.set_shuffle(true);
        let order = queue.run_from(1, all);
        assert_eq!(order.len(), 3);
        // a track that stops the list ends it, and one that is left out is not in it
        queue.set_shuffle(false);
        assert_eq!(
            queue.run_from(0, |t| if t.path.ends_with("1.flac") {
                Take::Stop
            } else {
                Take::Yes
            }),
            vec![0]
        );
        assert_eq!(
            queue.run_from(0, |t| if t.path.ends_with("1.flac") {
                Take::Skip
            } else {
                Take::Yes
            }),
            vec![0, 2]
        );
    }

    #[test]
    fn a_track_is_named_by_its_file_until_its_tags_are_read() {
        let track = Track::from_path(Path::new("/music/Águas de Março.flac"));
        assert_eq!(track.title, "Águas de Março");
        assert_eq!(track.uri(), "file:///music/%C3%81guas%20de%20Mar%C3%A7o.flac");
    }
}
