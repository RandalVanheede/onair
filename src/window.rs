//! The app window: a web page in the system's own browser engine, plus hotkeys that also work during a game.
use crate::{APP_NAME, server::App};
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::sync::{Arc, atomic::Ordering::Relaxed};
use std::time::{Duration, Instant};
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::WindowBuilder;
use wry::WebViewBuilder;

const DIGITS: [Code; 10] = [
    Code::Digit1, Code::Digit2, Code::Digit3, Code::Digit4, Code::Digit5,
    Code::Digit6, Code::Digit7, Code::Digit8, Code::Digit9, Code::Digit0,
];

enum Ask {
    Quit,
}

/// macOS only knows Cmd+Q, and copy and paste in text fields, when the app has a menu with them.
#[cfg(target_os = "macos")]
fn menu() -> muda::Result<(muda::Menu, muda::MenuId)> {
    use muda::accelerator::{Accelerator, Code, Modifiers};
    use muda::{Menu, MenuItem, PredefinedMenuItem as Item, Submenu};
    // our own Quit, because the standard one would end a live stream without asking
    let quit = MenuItem::new(format!("Quit {APP_NAME}"), true, Some(Accelerator::new(Modifiers::SUPER, Code::KeyQ)));
    let line = Item::separator();
    let app = Submenu::with_items(APP_NAME, true, &[&Item::hide(None), &Item::hide_others(None), &Item::show_all(None), &line, &quit])?;
    let edit = Submenu::with_items(
        "Edit",
        true,
        &[&Item::undo(None), &Item::redo(None), &line, &Item::cut(None), &Item::copy(None), &Item::paste(None), &Item::select_all(None)],
    )?;
    let window = Submenu::with_items("Window", true, &[&Item::minimize(None), &Item::fullscreen(None), &Item::close_window(None)])?;
    let menu = Menu::with_items(&[&app, &edit, &window])?;
    menu.init_for_nsapp();
    Ok((menu, quit.id().clone()))
}

pub fn run(started: Result<(tokio::runtime::Runtime, Arc<App>), String>) {
    let events = EventLoopBuilder::<Ask>::with_user_event().build();
    let proxy = events.create_proxy();
    let window = WindowBuilder::new()
        .with_title(APP_NAME)
        .with_inner_size(LogicalSize::new(1080.0, 720.0))
        .with_min_inner_size(LogicalSize::new(640.0, 480.0))
        .build(&events)
        .expect("a window can open");
    let mut page = WebViewBuilder::new().with_background_color((23, 52, 58, 255)).with_ipc_handler(move |m| {
        if m.body() == "quit" {
            let _ = proxy.send_event(Ask::Quit);
        }
    });
    page = match &started {
        Ok((_, app)) => page.with_url(format!("http://127.0.0.1:{}/?key={}", app.port, app.key)),
        Err(e) => {
            eprintln!("{e}");
            let text = e.replace('&', "&amp;").replace('<', "&lt;");
            page.with_html(format!(
                "<body style='background:#17343a;color:#f2f5ee;font:18px system-ui;padding:40px'><h1>{APP_NAME} could not start</h1><p>{text}</p>"
            ))
        }
    };
    #[cfg(target_os = "linux")]
    let view = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        page.build_gtk(window.default_vbox().expect("every tao window has a box"))
    };
    #[cfg(not(target_os = "linux"))]
    let view = page.build(&window);
    let view = view.expect("the system's web view works");

    // On Wayland the system doesn't allow these; the page listens to the same keys while it has focus
    let keys = GlobalHotKeyManager::new().ok();
    let combo = Modifiers::CONTROL | Modifiers::SHIFT;
    let pads: Vec<HotKey> = DIGITS.iter().map(|d| HotKey::new(Some(combo), *d)).collect();
    let mute = HotKey::new(Some(combo), Code::KeyM);
    if let Some(k) = &keys {
        for h in pads.iter().chain([&mute]) {
            let _ = k.register(*h); // another program may already use it
        }
    }
    #[cfg(target_os = "macos")]
    let menu = menu().inspect_err(|e| eprintln!("menu: {e}")).ok();
    events.run(move |event, _, flow| {
        let _ = (&keys, &window);
        #[allow(unused_mut)]
        let mut asked = matches!(event, Event::WindowEvent { event: WindowEvent::CloseRequested, .. });
        #[cfg(target_os = "macos")]
        while let Ok(e) = muda::MenuEvent::receiver().try_recv() {
            asked |= menu.as_ref().is_some_and(|(_, quit)| *quit == e.id);
        }
        *flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(50));
        let app = started.as_ref().ok().map(|(_, app)| app);
        while let Ok(e) = GlobalHotKeyEvent::receiver().try_recv() {
            let Some(app) = app.filter(|_| e.state() == HotKeyState::Pressed) else { continue };
            if e.id() == mute.id() {
                app.engine.muted.fetch_xor(true, Relaxed);
                app.engine.volumes();
            } else if let Some(i) = pads.iter().position(|p| p.id() == e.id()) {
                if let Some(emote) = app.engine.store.get().emotes.list.get(i) {
                    let _ = app.engine.fire(emote);
                }
            }
        }
        // LoopDestroyed: the system ends us, e.g. Quit in the Dock or logging out
        let mut quit = matches!(event, Event::UserEvent(Ask::Quit) | Event::LoopDestroyed);
        if asked && !quit {
            quit = !app.is_some_and(|a| a.engine.sending());
            if !quit {
                window.set_minimized(false);
                window.set_focus();
                let _ = view.evaluate_script("askQuit()");
            }
        }
        if quit {
            if let Some(app) = app {
                app.engine.shut_down();
            }
            #[cfg(target_os = "macos")]
            {
                unsafe extern "C" {
                    fn _exit(code: i32) -> !;
                }
                // everything is saved and stopped; a busy background thread must not keep the app open
                unsafe { _exit(0) }
            }
            #[cfg(not(target_os = "macos"))]
            {
                *flow = ControlFlow::Exit;
            }
        }
    });
}
