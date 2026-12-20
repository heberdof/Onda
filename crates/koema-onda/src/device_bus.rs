//! What Onda tells the system about the device it holds in the exclusive mode, and what it lets the
//! system ask: an interface of its own beside MPRIS, on the object `/org/koema/Onda`.
//!
//! * Properties: `Holding` (whether Onda holds a device in the exclusive mode), `Device` (its name to
//!   show), `HasVolume` (whether the device has a volume control Onda can move) and `Volume` (the
//!   device's own volume, 0 to 1). A change is signalled with `PropertiesChanged`.
//! * Methods: `VolumeUp` and `VolumeDown`, one step each. There is no method that sets a value, and
//!   nothing here starts the exclusive mode or answers the volume warning. A step is refused with a
//!   plain error unless Onda holds the device and the device has a control.
//!
//! Over gio's D-Bus, as MPRIS is. The connection is the caller's.

use std::{cell::RefCell, collections::HashMap, rc::Rc};

use glib::{Variant, VariantDict, variant::ToVariant};

use crate::player::{Player, StepRefused};

pub const PATH: &str = "/org/koema/Onda";
pub const INTERFACE: &str = "org.koema.Onda.Exclusive";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
/// The names of the errors a refused step answers with.
pub const NOT_HOLDING: &str = "org.koema.Onda.Error.NotHolding";
pub const NO_CONTROL: &str = "org.koema.Onda.Error.NoControl";

const XML: &str = r#"<node>
  <interface name="org.koema.Onda.Exclusive">
    <method name="VolumeUp"/>
    <method name="VolumeDown"/>
    <property name="Holding" type="b" access="read"/>
    <property name="Device" type="s" access="read"/>
    <property name="HasVolume" type="b" access="read"/>
    <property name="Volume" type="d" access="read"/>
  </interface>
</node>"#;

/// The interface on the bus, for as long as this lives.
pub struct Service {
    connection: gio::DBusConnection,
    registration: Option<gio::RegistrationId>,
}

/// What is said now. Without a device held, the name is empty and there is no volume.
fn announced(player: &Player) -> HashMap<&'static str, Variant> {
    let holding = player.holds_device();
    let level = player.held_device_level();
    let mut map = HashMap::new();
    map.insert("Holding", holding.to_variant());
    map.insert(
        "Device",
        player.held_device_label().unwrap_or_default().to_variant(),
    );
    map.insert("HasVolume", level.is_some().to_variant());
    map.insert("Volume", level.unwrap_or(0.0).to_variant());
    map
}

impl Service {
    /// Puts the interface on `connection` and keeps the bus told what changes.
    pub fn start(connection: &gio::DBusConnection, player: &Player) -> Result<Self, glib::Error> {
        let info = gio::DBusNodeInfo::for_xml(XML)?;
        let iface = info.lookup_interface(INTERFACE).expect("the interface");
        let last = Rc::new(RefCell::new(announced(player)));
        let (conn, p) = (connection.clone(), player.clone());
        player.connect(move |_| {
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
                        INTERFACE.to_variant(),
                        changed.end(),
                        Vec::<String>::new().to_variant(),
                    ])),
                );
            }
        });
        let (p_call, p_get) = (player.clone(), player.clone());
        let registration = connection
            .register_object(PATH, &iface)
            .method_call(move |_, _, _, _, method, _, invocation| {
                let up = match method {
                    "VolumeUp" => true,
                    "VolumeDown" => false,
                    _ => {
                        invocation
                            .return_dbus_error("org.freedesktop.DBus.Error.UnknownMethod", "no such method");
                        return;
                    }
                };
                match p_call.step_device_volume(up) {
                    Ok(_) => invocation.return_value(None),
                    Err(refused) => invocation.return_dbus_error(
                        match refused {
                            StepRefused::NotHolding => NOT_HOLDING,
                            StepRefused::NoControl => NO_CONTROL,
                        },
                        refused.say(),
                    ),
                }
            })
            .property(move |_, _, _, _, name| {
                announced(&p_get).remove(name).unwrap_or_else(|| 0u8.to_variant())
            })
            .build()?;
        Ok(Self {
            connection: connection.clone(),
            registration: Some(registration),
        })
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        if let Some(id) = self.registration.take() {
            let _ = self.connection.unregister_object(id);
        }
    }
}
