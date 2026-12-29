//! Stand-ins for the desktop's own services: a fake thread for each, with its own line to one of the private buses.
use gtk::gio::{self, prelude::*};
use gtk::glib::{self, Variant};
use std::sync::{Mutex, mpsc};
use std::time::Duration;

/// What was asked of the stand-ins, with the arguments.
static CALLS: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub fn calls() -> Vec<String> {
    CALLS.lock().unwrap().clone()
}

pub fn called(what: &str) -> bool {
    calls().iter().any(|c| c.contains(what))
}

pub fn forget() {
    CALLS.lock().unwrap().clear();
}

/// `bus`: SESSION or SYSTEM. `answer` gets the method and its arguments.
pub fn service(
    bus: &str,
    name: &'static str,
    path: &'static str,
    xml: &'static str,
    answer: impl Fn(&str, &Variant) -> Option<Variant> + Send + 'static,
) {
    let address = std::env::var(format!("DBUS_{bus}_BUS_ADDRESS")).unwrap();
    let (ready, wait) = mpsc::channel();
    std::thread::spawn(move || {
        let context = glib::MainContext::new();
        context
            .with_thread_default(|| {
                use gio::DBusConnectionFlags as F;
                let flags = F::AUTHENTICATION_CLIENT | F::MESSAGE_BUS_CONNECTION;
                let none = gio::Cancellable::NONE;
                let line = gio::DBusConnection::for_address_sync(&address, flags, None, none).unwrap();
                let info = gio::DBusNodeInfo::for_xml(xml).unwrap();
                let interface = info.interfaces()[0].clone();
                let answer = std::rc::Rc::new(answer);
                let (get, set) = (answer.clone(), answer.clone());
                line.register_object(path, &interface)
                    .method_call(move |_, _, _, _, method, args, invocation| {
                        CALLS.lock().unwrap().push(format!("{method}{}", args.print(false)));
                        if method == "Inhibit" {
                            return lock(invocation);
                        }
                        invocation.return_value(answer(method, &args).as_ref());
                    })
                    .property(move |_, _, _, _, property| get(property, &().to_variant()).unwrap())
                    .set_property(move |_, _, _, _, property, value| {
                        CALLS.lock().unwrap().push(format!("{property}={}", value.print(false)));
                        set(property, &value);
                        true
                    })
                    .build()
                    .unwrap();
                let (bus, own) = ("org.freedesktop.DBus", "/org/freedesktop/DBus");
                let args = (name, 4u32).to_variant();
                let flags = gio::DBusCallFlags::NONE;
                line.call_sync(Some(bus), own, bus, "RequestName", Some(&args), None, flags, 2000, none).unwrap();
                ready.send(()).unwrap();
                glib::MainLoop::new(Some(&context), false).run();
            })
            .unwrap();
    });
    wait.recv_timeout(Duration::from_secs(5)).unwrap();
}

/// logind's lock: a pipe that stays open as long as somebody holds the other end.
fn lock(invocation: gio::DBusMethodInvocation) {
    let (reader, writer) = std::io::pipe().unwrap();
    let fds = gio::UnixFDList::new();
    fds.append(&writer).unwrap();
    let handle = Variant::tuple_from_iter([glib::variant::Handle(0).to_variant()]);
    invocation.return_value_with_unix_fd_list(Some(&handle), Some(&fds));
    drop(writer);
    std::thread::spawn(move || {
        let mut reader = reader;
        let _ = std::io::copy(&mut reader, &mut std::io::sink());
        CALLS.lock().unwrap().push("released".into());
    });
}
