//! Dispatch GTK and winit on the same thread, including when a Wayland compositor
//! withholds frame callbacks from the egui window beneath a native webview.
use anyhow::{Result, bail};
use gtk::glib::{self, ControlFlow as SourceFlow, IOCondition, MainContext, Priority};
use std::{os::fd::AsRawFd, time::Duration};
use winit::event_loop::{ControlFlow, EventLoop};
use winit::platform::wayland::EventLoopExtWayland;

pub(super) fn run(
    name: &str,
    mut options: eframe::NativeOptions,
    create: eframe::AppCreator<'_>,
) -> Result<()> {
    let mut builder = EventLoop::<eframe::UserEvent>::with_user_event();
    if let Some(configure) = options.event_loop_builder.take() {
        configure(&mut builder);
    }
    let mut events = builder.build()?;
    if events.is_wayland() {
        // Winit schedules redraws with Wayland frame callbacks. A synchronous EGL
        // swap can wait forever when a GTK window covers the surface, preventing
        // this same thread from dispatching GTK or WebKit events.
        options.vsync = false;
    }
    let mut app = eframe::create_native(name, options, create, &events);
    let context = MainContext::default();
    let wake = glib_unix::fd_source_new(
        events.as_raw_fd(),
        IOCondition::IN,
        Some("winit display and user events"),
        Priority::DEFAULT,
        |_, _| SourceFlow::Continue,
    );
    wake.attach(Some(&context));

    let result = loop {
        let flow = match app.pump_eframe_app(&mut events, Some(Duration::ZERO)) {
            eframe::EframePumpStatus::Continue(flow) => flow,
            eframe::EframePumpStatus::Exit(code) => break code,
        };
        // Winit exposes its display and user-event wakeups through this fd. Its
        // next repaint deadline is separate and must also wake GLib's poll.
        let timer = if let ControlFlow::WaitUntil(deadline) = flow {
            let micros = deadline
                .saturating_duration_since(std::time::Instant::now())
                .as_micros();
            let millis = micros.div_ceil(1000).min(u128::from(u32::MAX)) as u64;
            let timer = glib::source::timeout_source_new(
                Duration::from_millis(millis),
                Some("winit repaint deadline"),
                Priority::DEFAULT,
                || SourceFlow::Break,
            );
            timer.attach(Some(&context));
            Some(timer)
        } else {
            None
        };
        context.iteration(flow != ControlFlow::Poll);
        if let Some(timer) = timer {
            timer.destroy();
        }
    };
    wake.destroy();
    if result != 0 {
        bail!("Desktop event loop exited with status {result}");
    }
    Ok(())
}
