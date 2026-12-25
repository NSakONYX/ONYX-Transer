//! Uses the freedesktop.org notification service over the session bus. GTK runs
//! the main loop that delivers its replies and signals.
use std::cell::RefCell;
use std::collections::HashMap;

use gio::{
    BusType, Cancellable, DBusCallFlags, DBusConnection, DBusSignalFlags,
    glib::{Variant, prelude::ToVariant},
};
use tauri::AppHandle;

use super::Permission;

const SERVICE: &str = "org.freedesktop.Notifications";
const OBJECT: &str = "/org/freedesktop/Notifications";
const REPLY_TIMEOUT: i32 = 5000;
const CLICKED: &str = "default";

thread_local! {
    // Used on the main thread only. The number is missing until the service
    // has answered.
    static SHOWN: RefCell<HashMap<String, Option<u32>>> = RefCell::default();
}

fn session_bus() -> Option<DBusConnection> {
    gio::bus_get_sync(BusType::Session, Cancellable::NONE).ok()
}

fn call(
    bus: &DBusConnection,
    method: &str,
    parameters: &Variant,
    done: impl FnOnce(Option<Variant>) + 'static,
) {
    bus.call(
        Some(SERVICE),
        OBJECT,
        SERVICE,
        method,
        Some(parameters),
        None,
        DBusCallFlags::NONE,
        REPLY_TIMEOUT,
        Cancellable::NONE,
        move |result| {
            if let Err(error) = &result {
                eprintln!("The notification service reported an error: {error}");
            }
            done(result.ok());
        },
    );
}

fn close(bus: &DBusConnection, number: u32) {
    call(bus, "CloseNotification", &(number,).to_variant(), |_| {});
}

fn request_for(number: u32) -> Option<String> {
    SHOWN.with_borrow(|shown| {
        shown
            .iter()
            .find(|(_, value)| **value == Some(number))
            .map(|(id, _)| id.clone())
    })
}

pub fn initialize(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let Some(bus) = session_bus() else { return };
        // The subscription lives as long as the process.
        #[allow(deprecated)]
        bus.signal_subscribe(
            Some(SERVICE),
            Some(SERVICE),
            None,
            Some(OBJECT),
            None,
            DBusSignalFlags::NONE,
            move |_, _, _, _, signal, parameters| match signal {
                "ActionInvoked" => {
                    if let Some((number, action)) = parameters.get::<(u32, String)>()
                        && action == CLICKED
                        && let Some(id) = request_for(number)
                    {
                        super::open(&handle, &id);
                    }
                }
                "NotificationClosed" => {
                    if let Some((number, _)) = parameters.get::<(u32, u32)>()
                        && let Some(id) = request_for(number)
                    {
                        SHOWN.with_borrow_mut(|shown| shown.remove(&id));
                    }
                }
                _ => {}
            },
        );
    });
}

pub fn show(app: &AppHandle, id: String, title: &'static str, body: &'static str) {
    let _ = app.run_on_main_thread(move || {
        let Some(bus) = session_bus() else { return };
        let icon = env!("CARGO_PKG_NAME");
        let hints = HashMap::from([("desktop-entry", icon.to_variant())]);
        let parameters = (
            "ONYX Transfer",
            0_u32,
            icon,
            title,
            body,
            vec![CLICKED, "Open"],
            hints,
            -1_i32,
        )
            .to_variant();
        SHOWN.with_borrow_mut(|shown| shown.insert(id.clone(), None));
        let connection = bus.clone();
        call(&bus, "Notify", &parameters, move |reply| {
            let number = reply.and_then(|reply| reply.get::<(u32,)>());
            SHOWN.with_borrow_mut(|shown| match (number, shown.get_mut(&id)) {
                (Some((number,)), Some(entry)) => *entry = Some(number),
                // The request closed before the service answered.
                (Some((number,)), None) => close(&connection, number),
                (None, _) => {
                    shown.remove(&id);
                }
            });
        });
    });
}

pub fn withdraw(app: &AppHandle, id: String) {
    let _ = app.run_on_main_thread(move || {
        let number = SHOWN.with_borrow_mut(|shown| shown.remove(&id)).flatten();
        if let (Some(number), Some(bus)) = (number, session_bus()) {
            close(&bus, number);
        }
    });
}

pub fn permission(_: &AppHandle) -> Permission {
    // The service has no permission to query, only whether it is there.
    let answered = session_bus().is_some_and(|bus| {
        bus.call_sync(
            Some(SERVICE),
            OBJECT,
            SERVICE,
            "GetServerInformation",
            None,
            None,
            DBusCallFlags::NONE,
            REPLY_TIMEOUT,
            Cancellable::NONE,
        )
        .is_ok()
    });
    if answered {
        Permission::Allowed
    } else {
        Permission::Unavailable
    }
}
