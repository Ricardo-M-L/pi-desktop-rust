use super::*;
use std::{
    io::{BufRead, BufReader},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const CASE: &str = "linux_appearance::tests::live_desktop_theme";
const SCHEMA: &str = "org.gnome.desktop.interface";

#[test]
fn live_desktop_theme() {
    if let Ok(address) = std::env::var("PI_QA_PRIVATE_APPEARANCE_BUS") {
        assert_eq!(std::env::var("DBUS_SESSION_BUS_ADDRESS").unwrap(), address);
        exercise();
        return;
    }
    // A private bus and a memory backend isolate this test from the real desktop
    // and from other concurrent tests using GLib's shared session connection.
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("interface.gschema.xml"),
        r#"<schemalist>
      <schema id="org.gnome.desktop.interface" path="/org/gnome/desktop/interface/">
        <key name="color-scheme" type="s"><default>'prefer-light'</default></key>
        <key name="gtk-theme" type="s"><default>'Adwaita'</default></key>
      </schema></schemalist>"#,
    )
    .unwrap();
    assert!(
        Command::new("glib-compile-schemas")
            .arg(dir.path())
            .status()
            .unwrap()
            .success()
    );
    let config = dir.path().join("bus.conf");
    std::fs::write(
        &config,
        r#"<busconfig><type>session</type><listen>unix:tmpdir=/tmp</listen>
      <policy context="default"><allow own="*"/><allow send_destination="*"/>
      <allow receive_sender="*"/></policy></busconfig>"#,
    )
    .unwrap();
    let mut bus = Command::new("dbus-daemon")
        .args(["--nofork", "--print-address=1"])
        .arg(format!("--config-file={}", config.display()))
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut address = String::new();
    BufReader::new(bus.stdout.take().unwrap())
        .read_line(&mut address)
        .unwrap();
    let address = address.trim();
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", CASE, "--nocapture"])
        .env("PI_QA_PRIVATE_APPEARANCE_BUS", address)
        .env("DBUS_SESSION_BUS_ADDRESS", address)
        .env("GSETTINGS_SCHEMA_DIR", dir.path())
        .env("GSETTINGS_BACKEND", "memory")
        .env("G_DEBUG", "fatal-criticals")
        .status();
    let _ = bus.kill();
    bus.wait().unwrap();
    assert!(child.unwrap().success());
}

fn until(mut ready: impl FnMut() -> bool) {
    let loop_context = glib::MainContext::default();
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        while loop_context.pending() {
            loop_context.iteration(false);
        }
        if ready() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "Desktop appearance did not change"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn exercise() {
    let bus = gio::bus_get_sync(gio::BusType::Session, None::<&gio::Cancellable>).unwrap();
    let info = gio::DBusNodeInfo::for_xml(
        r#"<node><interface name="org.freedesktop.portal.Settings">
        <method name="Read"><arg type="s" direction="in"/><arg type="s" direction="in"/>
        <arg type="v" direction="out"/></method>
        <signal name="SettingChanged"><arg type="s"/><arg type="s"/><arg type="v"/></signal>
        </interface></node>"#,
    )
    .unwrap()
    .lookup_interface(SETTINGS)
    .unwrap();
    let initial = Rc::new(Cell::new(1u32));
    let setting = initial.clone();
    let registration = bus
        .register_object(OBJECT, &info)
        .method_call(move |_, _, _, _, method, params, invocation| {
            assert_eq!(method, "Read");
            assert_eq!(
                params.get::<(String, String)>(),
                Some((APPEARANCE.into(), COLOR_SCHEME.into()))
            );
            let value = setting.get().to_variant().to_variant();
            invocation.return_value(Some(&(value,).to_variant()));
        })
        .build()
        .unwrap();
    let own = || {
        gio::bus_own_name_on_connection(
            &bus,
            PORTAL,
            gio::BusNameOwnerFlags::NONE,
            |_, _| (),
            |_, _| (),
        )
    };
    let signal = |code: u32| {
        bus.emit_signal(
            None,
            OBJECT,
            SETTINGS,
            "SettingChanged",
            Some(&(APPEARANCE, COLOR_SCHEME, code.to_variant()).to_variant()),
        )
        .unwrap();
    };

    let ctx = Context::default();
    ctx.set_theme(eframe::egui::ThemePreference::System);
    let watch = Appearance::new(&ctx);
    let expect = |system, resolved| {
        until(|| {
            let mut raw = eframe::egui::RawInput::default();
            watch.apply(&mut raw);
            if raw.system_theme != Some(system) {
                return false;
            }
            let _ = ctx.run(raw, |_| {});
            ctx.theme() == resolved
        });
    };
    let settings = gio::Settings::new(SCHEMA);
    expect(Theme::Light, Theme::Light);
    let first_owner = own();
    expect(Theme::Dark, Theme::Dark);
    signal(2);
    expect(Theme::Light, Theme::Light);
    settings.set_string(COLOR_SCHEME, "prefer-dark").unwrap();
    signal(0);
    expect(Theme::Dark, Theme::Dark);
    ctx.set_theme(Theme::Light);
    signal(2);
    expect(Theme::Light, Theme::Light);
    signal(1);
    expect(Theme::Dark, Theme::Light);
    ctx.set_theme(eframe::egui::ThemePreference::System);
    expect(Theme::Dark, Theme::Dark);

    settings.set_string(COLOR_SCHEME, "default").unwrap();
    gio::bus_unown_name(first_owner);
    expect(Theme::Light, Theme::Light);
    settings.set_string("gtk-theme", "Adwaita-dark").unwrap();
    expect(Theme::Dark, Theme::Dark);
    initial.set(2);
    let second_owner = own();
    expect(Theme::Light, Theme::Light);
    drop(watch);
    gio::bus_unown_name(second_owner);
    bus.unregister_object(registration).unwrap();
}
