//! The songs of the library in the order that the page shows them, and what changes in that list from one time to the
//! next. Nothing here touches the window: a long library is put in order away from its thread.

use std::{
    cmp::{Ordering, Reverse},
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
};

use crate::{
    i18n::{fill, gettext},
    library::{Kept, Song},
    track::Track,
};

/// What the songs are sorted by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Order {
    #[default]
    Title,
    Artist,
    Album,
    /// The newest in the library first.
    Added,
}

impl Order {
    pub const ALL: [Order; 4] = [Order::Title, Order::Artist, Order::Album, Order::Added];

    /// Its word in Onda's file.
    pub fn word(self) -> &'static str {
        match self {
            Order::Title => "title",
            Order::Artist => "artist",
            Order::Album => "album",
            Order::Added => "added",
        }
    }

    pub fn of(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|order| order.word() == word)
    }
}

/// The place of a song in the list. No two are the same.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    added: Reverse<i64>,
    names: [(bool, String); 2],
    /// Two albums of the same name stay apart.
    album: Option<AlbumId>,
    disc: u32,
    number: u32,
    path: PathBuf,
    id: (i64, i64),
}

/// A name as it is sorted: without regard to case nor to accents. One that is not known comes after the others.
fn plain(name: &str) -> (bool, String) {
    let apart = glib::normalize(name, glib::NormalizeMode::All);
    let bare: String = apart
        .chars()
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .collect();
    let bare = glib::casefold(bare.trim()).to_string();
    (bare.is_empty(), bare)
}

impl Key {
    /// `place`: the album the song is of, and the disc.
    fn of(kept: &Kept, title: &str, order: Order, place: Option<&(Arc<Heading>, u32)>) -> Self {
        let song = &kept.song;
        let none = || (false, String::new());
        let names = match order {
            Order::Title => [plain(title), none()],
            Order::Artist => [plain(&song.artist), plain(&song.album)],
            Order::Album => [
                plain(&song.album),
                place.map_or_else(none, |(album, _)| plain(&album.artist)),
            ],
            Order::Added => [none(), none()],
        };
        let place = place.filter(|_| matches!(order, Order::Artist | Order::Album));
        Self {
            added: Reverse(if order == Order::Added { kept.added } else { 0 }),
            names,
            album: place.map(|(album, _)| album.id.clone()),
            disc: place.map_or(0, |(_, disc)| *disc),
            number: song.number.filter(|_| place.is_some()).unwrap_or(0),
            path: song.sound.clone(),
            id: kept.id,
        }
    }
}

/// What tells an album from the others.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AlbumId {
    name: String,
    /// The folder it is in: the one that has the folders of its discs, when each has its own.
    folder: PathBuf,
    /// Whose it is, when there are others of that name there.
    of: String,
}

/// What is said of an album.
#[derive(Debug, PartialEq, Eq)]
struct Heading {
    id: AlbumId,
    name: String,
    artist: String,
}

/// The number of the disc that a folder of this name is for: "disco", "disc", "disk" or "cd" in any case, then a number
/// from 1 to 99 with no more than spaces, dashes, underlines or dots before it, then anything: "CD1", "Disc 2",
/// "Disco 03 - Ao vivo".
pub(crate) fn disc_of(folder: &Path) -> Option<u32> {
    let name = folder.file_name()?.to_str()?.to_lowercase();
    let rest = ["disco", "disc", "disk", "cd"]
        .iter()
        .find_map(|word| name.strip_prefix(word))?;
    let rest = rest.trim_start_matches([' ', '-', '_', '.']);
    let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
    // a year is not a disc
    rest[..end].parse().ok().filter(|disc| (1..=99).contains(disc))
}

/// A name as names are compared: its case does not count.
fn folded(name: &str) -> String {
    glib::casefold(glib::normalize(name.trim(), glib::NormalizeMode::DefaultCompose)).to_string()
}

/// The album of each of `songs`, and the disc there: none for one that does not name an album. Songs of the same album
/// name are one album when they are in the same folder. The folders of the discs count as the folder they are in; any
/// other two are two albums, for they may be two editions, or two copies. Who the album is of parts two that have the
/// same name in one folder.
fn places(songs: &[Arc<Kept>]) -> Vec<Option<(Arc<Heading>, u32)>> {
    // by the folder first
    let mut together: BTreeMap<(String, PathBuf), Vec<usize>> = BTreeMap::new();
    let mut discs = vec![0; songs.len()];
    for (at, kept) in songs.iter().enumerate() {
        let song = &kept.song;
        let name = folded(&song.album);
        if name.is_empty() {
            continue;
        }
        let folder = song.sound.parent().unwrap_or(Path::new(""));
        let of_disc = disc_of(folder);
        discs[at] = song.disc.or(of_disc).unwrap_or(0);
        let folder = folder.parent().filter(|_| of_disc.is_some()).unwrap_or(folder);
        together.entry((name, folder.to_owned())).or_default().push(at);
    }
    // then by whose they are: a song that does not say it goes with the others of its artist, or of its folder
    let mut albums: BTreeMap<AlbumId, Vec<usize>> = BTreeMap::new();
    for ((name, folder), of_folder) in together {
        let owners: BTreeSet<String> = of_folder
            .iter()
            .map(|&at| folded(&songs[at].song.album_artist))
            .filter(|owner| !owner.is_empty())
            .collect();
        let mut parts: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for at in of_folder {
            let song = &songs[at].song;
            let mut of = folded(&song.album_artist);
            if owners.len() < 2 {
                of.clear();
            } else if of.is_empty() && owners.contains(&folded(&song.artist)) {
                of = folded(&song.artist);
            }
            parts.entry(of).or_default().push(at);
        }
        for (of, part) in parts {
            let (name, folder) = (name.clone(), folder.clone());
            albums.insert(AlbumId { name, folder, of }, part);
        }
    }
    let mut places: Vec<_> = songs.iter().map(|_| None).collect();
    for (id, of_album) in albums {
        // the spelling that the first song has
        let first = of_album.iter().copied().min_by_key(|&at| songs[at].id);
        let first = &songs[first.expect("an album has songs")].song;
        let owner = of_album.iter().map(|&at| songs[at].song.album_artist.trim());
        let artist = match owner.into_iter().find(|owner| !owner.is_empty()) {
            Some(owner) => owner.to_owned(),
            None if of_album
                .iter()
                .all(|&at| folded(&songs[at].song.artist) == folded(&first.artist)) =>
            {
                first.artist.trim().to_owned()
            }
            None => gettext("Vários artistas"),
        };
        let name = first.album.trim().to_owned();
        let heading = Arc::new(Heading { id, name, artist });
        for at in of_album {
            places[at] = Some((heading.clone(), discs[at]));
        }
    }
    places
}

/// A song in the list.
#[derive(Debug, PartialEq, Eq)]
pub struct Row {
    pub kept: Arc<Kept>,
    pub title: String,
    key: Key,
}

/// An album of the library, with its songs in its order.
#[derive(Debug, PartialEq, Eq)]
pub struct Album {
    pub id: AlbumId,
    pub name: String,
    pub artist: String,
    pub rows: Vec<Arc<Row>>,
    place: (Reverse<i64>, [(bool, String); 2]),
}

impl Album {
    /// Whether none of its songs is within reach.
    pub fn away(&self) -> bool {
        self.rows.iter().all(|row| row.song().away)
    }

    /// The number of a song in it, with the disc before it when there are more and it is known.
    pub fn number(&self, row: &Row) -> String {
        let Some(number) = row.song().number else {
            return String::new();
        };
        if row.key.disc == 0 || self.rows.iter().all(|other| other.key.disc == row.key.disc) {
            return number.to_string();
        }
        format!("{}-{number:02}", row.key.disc)
    }
}

/// What has a place in a list.
pub trait Placed: PartialEq {
    fn place(&self, other: &Self) -> Ordering;
}

impl Placed for Row {
    fn place(&self, other: &Self) -> Ordering {
        self.key.cmp(&other.key)
    }
}

impl Placed for Album {
    fn place(&self, other: &Self) -> Ordering {
        (&self.place, &self.id).cmp(&(&other.place, &other.id))
    }
}

impl Row {
    pub fn song(&self) -> &Song {
        &self.kept.song
    }

    /// The song as the Fila has it.
    pub fn track(&self) -> Track {
        let song = self.song();
        Track {
            title: self.title.clone(),
            artist: song.artist.clone(),
            album: song.album.clone(),
            duration: song.duration,
            format: song.format.clone(),
            cue: song.cue,
            video: song.video,
            of_library: true,
            ..Track::from_path(&song.sound)
        }
    }
}

fn title(song: &Song) -> String {
    match (&song.cue, song.number) {
        _ if !song.title.is_empty() => song.title.clone(),
        (Some(_), Some(number)) => fill(gettext("Faixa {}"), &[&number.to_string()]),
        _ => Track::from_path(&song.sound).title,
    }
}

/// `songs` in `order`, and their albums in it: by the title, an album goes by its name.
pub fn sorted(songs: &[Arc<Kept>], order: Order) -> (Vec<Arc<Row>>, Vec<Arc<Album>>) {
    let places = places(songs);
    let row = |(kept, place): (&Arc<Kept>, &Option<(Arc<Heading>, u32)>), order| {
        let title = title(&kept.song);
        Arc::new(Row {
            key: Key::of(kept, &title, order, place.as_ref()),
            kept: kept.clone(),
            title,
        })
    };
    let mut rows: Vec<_> = songs.iter().zip(&places).map(|it| row(it, order)).collect();
    rows.sort_by(|a, b| a.key.cmp(&b.key));

    let mut albums: BTreeMap<&AlbumId, (&Heading, Vec<Arc<Row>>)> = BTreeMap::new();
    for (kept, place) in songs.iter().zip(&places) {
        if let Some((heading, _)) = place {
            let of = albums.entry(&heading.id).or_insert((heading, Vec::new()));
            of.1.push(row((kept, place), Order::Album));
        }
    }
    let album = |(id, (heading, mut rows)): (&AlbumId, (&Heading, Vec<Arc<Row>>))| {
        rows.sort_by(|a, b| a.place(b));
        let (name, artist) = (plain(&heading.name), plain(&heading.artist));
        let newest = rows.iter().map(|row| row.kept.added).max().unwrap_or(0);
        Arc::new(Album {
            id: id.clone(),
            name: heading.name.clone(),
            artist: heading.artist.clone(),
            place: match order {
                Order::Title | Order::Album => (Reverse(0), [name, artist]),
                Order::Artist => (Reverse(0), [artist, name]),
                Order::Added => (Reverse(newest), [name, artist]),
            },
            rows,
        })
    };
    let mut albums: Vec<_> = albums.into_iter().map(album).collect();
    albums.sort_by(|a, b| a.place(b));
    (rows, albums)
}

/// What makes a list of rows another one, both in the same order. The rows that stay are not touched, so that the list
/// on the screen does not move under the pointer.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// To do one after the other: where, how many rows go, and how many of the new list, from there on, come.
    pub splices: Vec<(usize, usize, usize)>,
    /// Where, in the new list, a row that stays says something else.
    pub again: Vec<usize>,
}

impl Changes {
    /// One list, `had` long, goes, and another, `new` long, comes.
    pub fn all(had: usize, new: usize) -> Self {
        Self {
            splices: vec![(0, had, new)],
            again: Vec::new(),
        }
    }
}

/// More pieces than this go in as one: each costs the window some work.
const PIECES: usize = 2000;

pub fn changes<T: Placed>(old: &[Arc<T>], new: &[Arc<T>]) -> Changes {
    let mut changes = Changes::default();
    let (mut from, mut at) = (0, 0);
    let mut piece = (0, 0, 0);
    while from < old.len() || at < new.len() {
        let which = match (old.get(from), new.get(at)) {
            (Some(old), Some(new)) => old.place(new),
            (Some(_), None) => Ordering::Less,
            (None, _) => Ordering::Greater,
        };
        if which.is_eq() {
            if old[from] != new[at] {
                changes.again.push(at);
            }
            if (piece.1, piece.2) != (0, 0) {
                changes.splices.push(piece);
            }
            (from, at) = (from + 1, at + 1);
            piece = (at, 0, 0);
        } else if which.is_lt() {
            (from, piece.1) = (from + 1, piece.1 + 1);
        } else {
            (at, piece.2) = (at + 1, piece.2 + 1);
        }
    }
    if (piece.1, piece.2) != (0, 0) {
        changes.splices.push(piece);
    }
    // shortcut: a list that changes in very many places at once may move on the screen; it takes a folder of thousands
    // of songs coming or going within a second
    if changes.splices.len() > PIECES {
        let first = changes.splices[0].0;
        let last = changes.splices[changes.splices.len() - 1];
        let left = new.len() - (last.0 + last.2);
        changes.splices = vec![(first, old.len() - left - first, new.len() - left - first)];
        changes.again.retain(|at| !(first..new.len() - left).contains(at));
    }
    changes
}

/// How long the songs take, in nanoseconds, as far as it is known.
pub fn length(rows: &[Arc<Row>]) -> u64 {
    rows.iter().filter_map(|row| row.song().duration).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept(id: i64, title: &str, artist: &str, album: &str, added: i64) -> Arc<Kept> {
        let song = Song {
            sound: format!("/music/{id:03}.flac").into(),
            title: title.into(),
            artist: artist.into(),
            album: album.into(),
            ..Song::default()
        };
        let id = (id, 0);
        Arc::new(Kept { id, added, song })
    }

    fn titles(rows: &[Arc<Row>]) -> Vec<&str> {
        rows.iter().map(|row| row.title.as_str()).collect()
    }

    #[test]
    fn case_and_accents_do_not_part_names_and_the_unknown_come_last() {
        let songs = [
            kept(1, "Zebra", "", "", 5),
            kept(2, "água", "Élis", "B", 9),
            kept(3, "Agua", "elis", "A", 1),
            kept(4, "ÁGUA", "ELIS", "a", 1),
            kept(5, "Agulha", "Ana", "", 7),
        ];
        let by = |order| {
            let rows = sorted(&songs, order).0;
            rows.iter().map(|row| row.kept.id.0).collect::<Vec<_>>()
        };
        assert_eq!(by(Order::Title), [2, 3, 4, 5, 1]);
        assert_eq!(by(Order::Artist), [5, 3, 4, 2, 1]);
        assert_eq!(by(Order::Album), [3, 4, 2, 1, 5]);
        assert_eq!(by(Order::Added), [2, 5, 1, 3, 4]);
    }

    #[test]
    fn an_album_goes_by_its_discs_and_numbers_and_not_mixed_with_another_of_its_name() {
        let song = |id: i64, of: &str, disc, number| {
            let mut kept = Arc::unwrap_or_clone(kept(id, "", "", "Ao vivo", 0));
            kept.song.album_artist = of.into();
            (kept.song.disc, kept.song.number) = (Some(disc), Some(number));
            Arc::new(kept)
        };
        let songs = [
            song(1, "B", 1, 1),
            song(2, "A", 2, 1),
            song(3, "A", 1, 10),
            song(4, "A", 1, 9),
        ];
        assert_eq!(
            titles(&sorted(&songs, Order::Album).0),
            ["004", "003", "002", "001"]
        );
    }

    /// Does the changes to a list as the page does.
    fn follow(old: &[Arc<Row>], new: &[Arc<Row>], changes: &Changes) -> Vec<Arc<Row>> {
        let mut list = old.to_vec();
        for &(at, gone, came) in &changes.splices {
            list.splice(at..at + gone, new[at..at + came].iter().cloned());
        }
        changes.again.iter().for_each(|&at| list[at] = new[at].clone());
        list
    }

    #[test]
    fn a_list_becomes_the_other_and_the_rows_that_stay_are_not_touched() {
        let all: Vec<_> = (0..5000)
            .map(|id| kept(id, &format!("{id:04}"), "", "", 0))
            .collect();
        let some = |keep: &dyn Fn(i64) -> bool| {
            let some: Vec<_> = all.iter().filter(|kept| keep(kept.id.0)).cloned().collect();
            sorted(&some, Order::Title).0
        };
        let lists = [
            some(&|_| false),
            some(&|id| id % 7 == 0),
            some(&|id| id % 100 < 90),
            some(&|id| id < 500),
            some(&|id| (100..103).contains(&id)),
            some(&|id| id % 2 == 0),
            some(&|_| true),
        ];
        for old in &lists {
            for new in &lists {
                assert_eq!(follow(old, new, &changes(old, new)), *new);
            }
        }
        assert_eq!(changes(&lists[2], &lists[2]), Changes::default());
        let come = changes(&lists[2], &lists[6]);
        assert_eq!(come.splices.len(), 50);
        assert!(
            come.splices
                .iter()
                .all(|&(at, gone, came)| (at % 100, gone, came) == (90, 0, 10))
        );
        assert_eq!(
            changes(&lists[5], &lists[6]).splices.len(),
            1,
            "too many pieces go as one"
        );

        // one that is out of reach stays where it is, and one with another name goes there
        let mut songs = all.clone();
        Arc::make_mut(&mut songs[30]).song.away = true;
        Arc::make_mut(&mut songs[40]).song.title = "0700b".into();
        let new = sorted(&songs, Order::Title).0;
        let found = changes(&lists[6], &new);
        assert_eq!(
            (found.again.as_slice(), found.splices.as_slice()),
            (&[30][..], &[(40, 1, 0), (700, 0, 1)][..])
        );
        assert_eq!(follow(&lists[6], &new, &found), new);
    }

    #[test]
    fn a_song_with_no_title_is_called_by_its_number_in_the_sheet_or_by_its_file() {
        let mut kept = Arc::unwrap_or_clone(kept(1, "", "", "", 0));
        assert_eq!(title(&kept.song), "001");
        kept.song.cue = Some(onda_exclusivo::Span { from: 0, to: None });
        kept.song.number = Some(4);
        assert_eq!(title(&kept.song), "Faixa 4");
        let row = &sorted(&[Arc::new(kept)], Order::Title).0[0];
        assert!(row.track().cue.is_some() && row.track().of_library && !row.track().read);
    }

    /// A song: its path, artist, album, who the album is of, disc and number (0 when the file does not say).
    fn of_album(at: (&str, &str, &str, &str, u32, u32)) -> Arc<Kept> {
        let (path, artist, album, owner, disc, number) = at;
        let id = path
            .bytes()
            .fold(0i64, |id, byte| id.wrapping_mul(31).wrapping_add(i64::from(byte)));
        let id = (id, 0);
        let some = |number: u32| (number > 0).then_some(number);
        let song = Song {
            sound: path.into(),
            artist: artist.into(),
            album: album.into(),
            album_artist: owner.into(),
            disc: some(disc),
            number: some(number),
            ..Song::default()
        };
        Arc::new(Kept { id, added: 0, song })
    }

    /// The albums: name, artist and the files in their order, by the end of their paths.
    fn albums(songs: &[(&str, &str, &str, &str, u32, u32)]) -> Vec<String> {
        let mut songs: Vec<_> = songs.iter().map(|&song| of_album(song)).collect();
        let tell = |songs: &[Arc<Kept>]| -> Vec<String> {
            let albums = sorted(songs, Order::Title).1;
            let files = |album: &Album| {
                let names = album.rows.iter().map(|row| row.song().sound.to_str().unwrap());
                names
                    .map(|name| name.trim_start_matches("/m/"))
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            albums
                .iter()
                .map(|album| format!("{} ({}): {}", album.name, album.artist, files(album)))
                .collect()
        };
        let told = tell(&songs);
        songs.reverse();
        assert_eq!(tell(&songs), told, "whatever comes first");
        told
    }

    #[test]
    fn a_collection_is_one_album_and_a_song_with_no_album_is_in_none() {
        assert_eq!(
            albums(&[
                ("/m/c/3", "Lia", "Coletânea", "", 0, 3),
                ("/m/c/1", "Ana", "Coletânea", "", 0, 1),
                ("/m/c/2", "Bia", "coletânea ", "", 0, 2),
                ("/m/c/4", "Ana", "", "", 0, 4),
                ("/m/c/5", "Ana", "  ", "", 0, 5),
            ]),
            ["Coletânea (Vários artistas): c/1 c/2 c/3"]
        );
    }

    #[test]
    fn the_folders_of_the_discs_are_one_album_in_the_order_of_the_discs() {
        assert_eq!(
            albums(&[
                // the files say no disc: the folders do
                ("/m/a/CD2/1", "Ana", "Duplo", "", 0, 1),
                ("/m/a/CD1/2", "Ana", "Duplo", "", 0, 2),
                ("/m/a/CD1/1", "Bia", "Duplo", "", 0, 1),
                ("/m/a/Disco 10 - Extras/1", "Lia", "Duplo", "", 0, 1),
                // numbers that are missing or the same twice have an order too
                ("/m/b/z", "Ana", "Solto", "", 0, 0),
                ("/m/b/y", "Ana", "Solto", "", 0, 0),
                ("/m/b/x", "Ana", "Solto", "", 0, 7),
                ("/m/b/w", "Ana", "Solto", "", 0, 7),
            ]),
            [
                "Duplo (Vários artistas): a/CD1/1 a/CD1/2 a/CD2/1 a/Disco 10 - Extras/1",
                "Solto (Ana): b/y b/z b/w b/x",
            ]
        );
    }

    #[test]
    fn the_songs_of_a_sheet_are_one_album_in_its_order() {
        // one file for all of them, which SQLite may give in any order
        let songs: Vec<_> = [3, 1, 2]
            .map(|number| {
                let song = Song {
                    sound: "/m/Um disco.flac".into(),
                    cue: Some(onda_exclusivo::Span {
                        from: u64::from(number) * 60_000_000_000,
                        to: None,
                    }),
                    title: format!("Faixa {number}"),
                    artist: format!("Convidada {number}"),
                    album: "Um disco".into(),
                    album_artist: "Ana".into(),
                    number: Some(number),
                    ..Song::default()
                };
                let id = (1, i64::from(number) - 1);
                Arc::new(Kept { id, added: 0, song })
            })
            .into();
        let albums = sorted(&songs, Order::Title).1;
        assert_eq!(albums.len(), 1);
        assert_eq!(albums[0].artist, "Ana");
        let titles: Vec<_> = albums[0].rows.iter().map(|row| row.title.as_str()).collect();
        assert_eq!(titles, ["Faixa 1", "Faixa 2", "Faixa 3"]);
    }

    #[test]
    fn two_albums_of_the_same_name_do_not_mix() {
        assert_eq!(
            albums(&[
                // folders side by side, of two artists
                ("/m/ana/1", "Ana", "Ao vivo", "", 0, 1),
                ("/m/ana/2", "Ana", "Ao vivo", "", 0, 2),
                ("/m/bia/1", "Bia", "Ao vivo", "", 0, 1),
                ("/m/bia/2", "Bia", "Ao vivo", "", 0, 2),
                // one folder with all the music, and the albums say whose they are; one song of each does not
                ("/t/1", "Caio", "Ao vivo", "Caio", 0, 1),
                ("/t/2", "Caio", "Ao vivo", "", 0, 2),
                ("/t/3", "Duda feat. Ana", "Ao vivo", "Duda", 0, 1),
                ("/t/4", "Duda", "Ao vivo", "", 0, 2),
                // of the same artist, in two folders side by side that are not for discs: two editions
                ("/s/1990/1", "Eva", "Ao vivo", "Eva", 0, 1),
                ("/s/1990/2", "Eva", "Ao vivo", "Eva", 0, 2),
                ("/s/Remaster/1", "Eva", "Ao vivo", "Eva", 0, 1),
                ("/s/Remaster/2", "Eva", "Ao vivo", "Eva", 0, 2),
                // the years are not discs
                ("/y/CD 1994/1", "Gil", "Ao vivo", "", 0, 1),
                ("/y/CD 1999/1", "Gil", "Ao vivo", "", 0, 1),
                // and two copies, each with the folders of its discs
                ("/r/FLAC/CD1/1", "Fia", "Ao vivo", "", 0, 1),
                ("/r/FLAC/CD2/1", "Fia", "Ao vivo", "", 0, 1),
                ("/r/MP3/CD1/1", "Fia", "Ao vivo", "", 0, 1),
                ("/r/MP3/CD2/1", "Fia", "Ao vivo", "", 0, 1),
            ]),
            [
                "Ao vivo (Ana): ana/1 ana/2",
                "Ao vivo (Bia): bia/1 bia/2",
                "Ao vivo (Caio): /t/1 /t/2",
                "Ao vivo (Duda): /t/3 /t/4",
                "Ao vivo (Eva): /s/1990/1 /s/1990/2",
                "Ao vivo (Eva): /s/Remaster/1 /s/Remaster/2",
                "Ao vivo (Fia): /r/FLAC/CD1/1 /r/FLAC/CD2/1",
                "Ao vivo (Fia): /r/MP3/CD1/1 /r/MP3/CD2/1",
                "Ao vivo (Gil): /y/CD 1994/1",
                "Ao vivo (Gil): /y/CD 1999/1",
            ]
        );
    }

    #[test]
    fn the_folders_that_are_for_a_disc() {
        let of = |name: &str| disc_of(&Path::new("/m").join(name));
        for (name, disc) in [
            ("CD1", 1),
            ("cd 02", 2),
            ("Disc-3", 3),
            ("DISK_4", 4),
            ("Disco 05 - Ao vivo", 5),
            ("CD.6 (Extras)", 6),
            ("CD99", 99),
        ] {
            assert_eq!(of(name), Some(disc), "{name}");
        }
        for name in [
            "1990",
            "Remaster",
            "FLAC",
            "CD",
            "CDs",
            "Discografia",
            "Disc One",
            "Ao vivo CD1",
            "Volume 1",
            "CD 1994",
            "Disco 2000",
            "CD100",
            "CD0",
        ] {
            assert_eq!(of(name), None, "{name}");
        }
    }

    #[test]
    fn who_the_album_is_of_in_some_of_its_songs_is_enough() {
        assert_eq!(
            albums(&[
                ("/m/a/1", "Ana", "Um", "Ana", 0, 1),
                ("/m/a/2", "Ana e Bia", "Um", "", 0, 2),
            ]),
            ["Um (Ana): a/1 a/2"]
        );
    }

    #[test]
    fn the_list_by_album_keeps_together_what_is_one_album() {
        let songs: Vec<_> = [
            ("/m/ana/1", "Vários 1", "Ao vivo", "", 0, 1),
            ("/m/ana/2", "Vários 2", "Ao vivo", "", 0, 2),
            ("/n/bia/1", "Vários 3", "Ao vivo", "", 0, 1),
            ("/n/bia/2", "Vários 4", "Ao vivo", "", 0, 2),
            ("/o/1", "Ana", "Um", "Ana", 0, 1),
            ("/o/2", "Ana", "Um", "", 0, 2),
        ]
        .into_iter()
        .map(of_album)
        .collect();
        let rows = sorted(&songs, Order::Album).0;
        let paths: Vec<_> = rows
            .iter()
            .map(|row| row.song().sound.to_str().unwrap())
            .collect();
        assert_eq!(
            paths,
            ["/m/ana/1", "/m/ana/2", "/n/bia/1", "/n/bia/2", "/o/1", "/o/2"]
        );
    }

    #[test]
    fn the_number_says_the_disc_when_there_are_more() {
        let of = |songs: &[(&str, &str, &str, &str, u32, u32)]| {
            let songs: Vec<_> = songs.iter().map(|&song| of_album(song)).collect();
            let album = sorted(&songs, Order::Title).1.remove(0);
            album.rows.iter().map(|row| album.number(row)).collect::<Vec<_>>()
        };
        assert_eq!(
            of(&[("/a/1", "A", "B", "", 1, 3), ("/a/2", "A", "B", "", 1, 0)]),
            ["", "3"]
        );
        assert_eq!(
            of(&[("/a/1", "A", "B", "", 1, 3), ("/a/2", "A", "B", "", 2, 3)]),
            ["1-03", "2-03"]
        );
        // a disc that is not known is not said
        assert_eq!(
            of(&[("/a/1", "A", "B", "", 0, 3), ("/a/2", "A", "B", "", 2, 3)]),
            ["3", "2-03"]
        );
    }
}
