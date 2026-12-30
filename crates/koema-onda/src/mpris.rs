//! MPRIS, the way a desktop talks to a player (a desktop's media widget, the media keys): the
//! root and the player interfaces, written over gio's D-Bus, which GTK already brings. The connection
//! is the caller's: the program hands over its session bus, a test a private one.

use std::{cell::RefCell, collections::HashMap, rc::Rc};

use glib::{Variant, VariantDict, variant::ToVariant};

use crate::{
    player::{Event, Player, Repeat, State},
    track::Track,
};

/// The kinds Onda opens, as the desktop entry lists them (a test keeps the two lists equal).
pub const SUPPORTED_MIME_TYPES: [&str; 26] = [
    "audio/flac",
    "audio/x-flac",
    "audio/mpeg",
    "audio/ogg",
    "audio/x-vorbis+ogg",
    "audio/x-opus+ogg",
    "audio/x-wav",
    "audio/x-aiff",
    "audio/mp4",
    "audio/x-m4a",
    "audio/aac",
    "audio/x-ms-wma",
    "audio/x-matroska",
    "audio/webm",
    "video/mp4",
    "video/x-m4v",
    "video/x-matroska",
    "video/webm",
    "video/x-msvideo",
    "video/quicktime",
    "video/mpeg",
    "video/ogg",
    "video/x-ms-wmv",
    "video/mp2t",
    "application/x-cue",
    "audio/x-mpegurl",
];

pub const PATH: &str = "/org/mpris/MediaPlayer2";
pub const ROOT: &str = "org.mpris.MediaPlayer2";
pub const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
pub const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
/// The name Onda takes on the bus.
pub const BUS_NAME: &str = "org.mpris.MediaPlayer2.koema-onda";
const DESKTOP_ENTRY: &str = "org.koema.Onda";

const XML: &str = r#"<node>
  <interface name="org.mpris.MediaPlayer2">
    <method name="Raise"/>
    <method name="Quit"/>
    <property name="CanQuit" type="b" access="read"/>
    <property name="CanRaise" type="b" access="read"/>
    <property name="HasTrackList" type="b" access="read"/>
    <property name="Identity" type="s" access="read"/>
    <property name="DesktopEntry" type="s" access="read"/>
    <property name="SupportedUriSchemes" type="as" access="read"/>
    <property name="SupportedMimeTypes" type="as" access="read"/>
  </interface>
  <interface name="org.mpris.MediaPlayer2.Player">
    <method name="Next"/>
    <method name="Previous"/>
    <method name="Pause"/>
    <method name="PlayPause"/>
    <method name="Stop"/>
    <method name="Play"/>
    <method name="Seek"><arg direction="in" name="Offset" type="x"/></method>
    <method name="SetPosition"><arg direction="in" name="TrackId" type="o"/><arg direction="in" name="Position" type="x"/></method>
    <method name="OpenUri"><arg direction="in" name="Uri" type="s"/></method>
    <signal name="Seeked"><arg name="Position" type="x"/></signal>
    <property name="PlaybackStatus" type="s" access="read"/>
    <property name="LoopStatus" type="s" access="readwrite"/>
    <property name="Shuffle" type="b" access="readwrite"/>
    <property name="Rate" type="d" access="readwrite"/>
    <property name="MinimumRate" type="d" access="read"/>
    <property name="MaximumRate" type="d" access="read"/>
    <property name="Metadata" type="a{sv}" access="read"/>
    <property name="Volume" type="d" access="readwrite"/>
    <property name="Position" type="x" access="read"/>
    <property name="CanGoNext" type="b" access="read"/>
    <property name="CanGoPrevious" type="b" access="read"/>
    <property name="CanPlay" type="b" access="read"/>
    <property name="CanPause" type="b" access="read"/>
    <property name="CanSeek" type="b" access="read"/>
    <property name="CanControl" type="b" access="read"/>
  </interface>
</node>"#;

/// What the window lets the bus do beyond playing.
pub struct Hooks {
    pub raise: Box<dyn Fn()>,
    pub quit: Box<dyn Fn()>,
    /// `OpenUri`: a file the bus asked to play.
    pub open: Box<dyn Fn(std::path::PathBuf)>,
}

/// Onda on the bus, for as long as this lives.
pub struct Service {
    connection: gio::DBusConnection,
    registrations: Vec<gio::RegistrationId>,
    owner: Option<gio::OwnerId>,
}

fn track_id(track: &Track) -> String {
    format!("/org/koema/Onda/track/{}", track.id)
}

fn metadata(track: Option<&Track>) -> Variant {
    let dict = VariantDict::new(None);
    if let Some(track) = track {
        let id = glib::variant::ObjectPath::try_from(track_id(track)).expect("a valid path");
        dict.insert_value("mpris:trackid", &id.to_variant());
        if let Some(length) = track.duration {
            dict.insert_value("mpris:length", &((length / 1000) as i64).to_variant());
        }
        if let Some(cover) = &track.cover
            && let Ok(uri) = glib::filename_to_uri(cover, None)
        {
            dict.insert_value("mpris:artUrl", &uri.as_str().to_variant());
        }
        dict.insert_value("xesam:title", &track.title.to_variant());
        if !track.artist.is_empty() {
            dict.insert_value("xesam:artist", &vec![track.artist.clone()].to_variant());
        }
        if !track.album.is_empty() {
            dict.insert_value("xesam:album", &track.album.to_variant());
        }
        if let Some(lyrics) = &track.lyrics {
            dict.insert_value("xesam:asText", &(**lyrics).to_variant());
        }
        dict.insert_value("xesam:url", &track.uri().to_variant());
    }
    dict.end()
}

fn loop_status(repeat: Repeat) -> &'static str {
    match repeat {
        Repeat::Off => "None",
        Repeat::Queue => "Playlist",
        Repeat::Track => "Track",
    }
}

fn status(state: State) -> &'static str {
    match state {
        State::Playing => "Playing",
        State::Paused => "Paused",
        State::Stopped => "Stopped",
    }
}

/// The properties that are announced when they change (the position is not: it is read).
fn announced(player: &Player) -> HashMap<&'static str, Variant> {
    let track = player.current_track();
    let state = player.state();
    let playable = track.as_ref().is_some_and(|t| t.problem.is_none());
    let mut map = HashMap::new();
    map.insert("PlaybackStatus", status(state).to_variant());
    map.insert("Metadata", metadata(track.as_ref()));
    map.insert("LoopStatus", loop_status(player.repeat()).to_variant());
    map.insert("Shuffle", player.shuffle().to_variant());
    map.insert("Volume", player.volume().to_variant());
    map.insert("CanGoNext", player.can_go_next().to_variant());
    map.insert("CanGoPrevious", player.can_go_previous().to_variant());
    map.insert("CanPlay", (playable || state != State::Stopped).to_variant());
    map.insert("CanPause", (state != State::Stopped).to_variant());
    map.insert("CanSeek", player.can_seek().to_variant());
    map.insert("CanControl", true.to_variant());
    map
}

fn micros(nanoseconds: u64) -> i64 {
    (nanoseconds / 1000) as i64
}

impl Service {
    /// Puts Onda on `connection` as an MPRIS player and keeps the bus told what changes.
    pub fn start(
        connection: &gio::DBusConnection,
        player: &Player,
        hooks: Hooks,
    ) -> Result<Self, glib::Error> {
        let info = gio::DBusNodeInfo::for_xml(XML)?;
        let hooks = Rc::new(hooks);
        let mut registrations = Vec::new();

        let root = info.lookup_interface(ROOT).expect("the root interface");
        let h = hooks.clone();
        registrations.push(
            connection
                .register_object(PATH, &root)
                .method_call(move |_, _, _, _, method, _, invocation| {
                    match method {
                        "Raise" => (h.raise)(),
                        "Quit" => (h.quit)(),
                        _ => {
                            invocation.return_dbus_error(
                                "org.freedesktop.DBus.Error.UnknownMethod",
                                "no such method",
                            );
                            return;
                        }
                    }
                    invocation.return_value(None);
                })
                .property(|_, _, _, _, name| match name {
                    "CanQuit" | "CanRaise" => true.to_variant(),
                    "HasTrackList" => false.to_variant(),
                    "Identity" => "Onda".to_variant(),
                    "DesktopEntry" => DESKTOP_ENTRY.to_variant(),
                    "SupportedUriSchemes" => vec!["file".to_owned()].to_variant(),
                    "SupportedMimeTypes" => SUPPORTED_MIME_TYPES.map(str::to_owned).to_vec().to_variant(),
                    _ => 0u8.to_variant(),
                })
                .build()?,
        );

        let iface = info.lookup_interface(PLAYER).expect("the player interface");
        let (p_call, p_get, p_set) = (player.clone(), player.clone(), player.clone());
        let h = hooks.clone();
        registrations.push(
            connection
                .register_object(PATH, &iface)
                .method_call(move |_, _, _, _, method, args, invocation| {
                    let p = &p_call;
                    match method {
                        "Next" => p.next(),
                        "Previous" => p.previous(),
                        "Pause" => p.pause(),
                        "Play" => p.play(),
                        "PlayPause" => p.toggle(),
                        "Stop" => p.stop(),
                        // where the position cannot be moved (nothing plays), CanSeek says so and a Seek or a
                        // SetPosition changes nothing
                        "Seek" if !p.can_seek() => {}
                        "Seek" => {
                            let (offset,) = args.get::<(i64,)>().unwrap_or_default();
                            if let Some(now) = p.place_to_skip_from() {
                                let to = now.saturating_add_signed(offset.saturating_mul(1000));
                                match p.duration() {
                                    Some(length) if to >= length => p.next(),
                                    _ => p.seek(to),
                                }
                            }
                        }
                        "SetPosition" if !p.can_seek() => {}
                        "SetPosition" => {
                            let (id, position) = args.get::<(String, i64)>().unwrap_or_default();
                            let current = p.current_track().map(|t| track_id(&t));
                            // a length that is not known yet is compared when it is
                            let inside = position >= 0
                                && p.duration()
                                    .is_none_or(|d| (position as u64).saturating_mul(1000) <= d);
                            // a position for another track, or outside this one, is ignored, as the standard says
                            if current.as_deref() == Some(id.as_str()) && inside {
                                p.seek((position as u64).saturating_mul(1000));
                            }
                        }
                        "OpenUri" => {
                            let (uri,) = args.get::<(String,)>().unwrap_or_default();
                            match glib::filename_from_uri(&uri) {
                                Ok((path, _)) => (h.open)(path),
                                Err(_) => {
                                    invocation.return_dbus_error(
                                        "org.freedesktop.DBus.Error.InvalidArgs",
                                        "only file addresses play",
                                    );
                                    return;
                                }
                            }
                        }
                        _ => {
                            invocation.return_dbus_error(
                                "org.freedesktop.DBus.Error.UnknownMethod",
                                "no such method",
                            );
                            return;
                        }
                    }
                    invocation.return_value(None);
                })
                .property(move |_, _, _, _, name| {
                    let p = &p_get;
                    match name {
                        "Rate" | "MinimumRate" | "MaximumRate" => 1.0f64.to_variant(),
                        "Position" => micros(p.position().unwrap_or(0)).to_variant(),
                        other => announced(p).remove(other).unwrap_or_else(|| 0u8.to_variant()),
                    }
                })
                .set_property(move |_, _, _, _, name, value| match name {
                    "Volume" => value
                        .get::<f64>()
                        .map(|volume| p_set.set_volume(volume))
                        .is_some(),
                    // the rate cannot change: the only one is 1
                    "Rate" => value.get::<f64>().is_some(),
                    "LoopStatus" => match value.get::<String>().as_deref() {
                        Some("None") => {
                            p_set.set_repeat(Repeat::Off);
                            true
                        }
                        Some("Playlist") => {
                            p_set.set_repeat(Repeat::Queue);
                            true
                        }
                        Some("Track") => {
                            p_set.set_repeat(Repeat::Track);
                            true
                        }
                        _ => false,
                    },
                    "Shuffle" => value.get::<bool>().map(|on| p_set.set_shuffle(on)).is_some(),
                    _ => false,
                })
                .build()?,
        );

        // what changes is told once: the bus gets the properties that differ from the last time
        let last = Rc::new(RefCell::new(announced(player)));
        let (conn, p) = (connection.clone(), player.clone());
        player.connect(move |event| {
            if let Event::Seeked(at) = event {
                let _ = conn.emit_signal(
                    None::<&str>,
                    PATH,
                    PLAYER,
                    "Seeked",
                    Some(&(micros(*at),).to_variant()),
                );
            }
            let now = announced(&p);
            let changed = VariantDict::new(None);
            let mut any = false;
            for (name, value) in &now {
                if last.borrow().get(name) != Some(value) {
                    changed.insert_value(name, value);
                    any = true;
                }
            }
            if any {
                *last.borrow_mut() = now;
                let _ = conn.emit_signal(
                    None::<&str>,
                    PATH,
                    PROPERTIES,
                    "PropertiesChanged",
                    Some(&Variant::tuple_from_iter([
                        PLAYER.to_variant(),
                        changed.end(),
                        Vec::<String>::new().to_variant(),
                    ])),
                );
            }
        });

        // the objects before the name: a call that comes with the name finds them
        let owner = gio::bus_own_name_on_connection(
            connection,
            BUS_NAME,
            gio::BusNameOwnerFlags::NONE,
            |_, _| {},
            |_, name| eprintln!("koema-onda: the bus did not give the name {name}"),
        );
        Ok(Self {
            connection: connection.clone(),
            registrations,
            owner: Some(owner),
        })
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        if let Some(owner) = self.owner.take() {
            gio::bus_unown_name(owner);
        }
        for id in self.registrations.drain(..) {
            let _ = self.connection.unregister_object(id);
        }
    }
}
