//! The app window: a web page in the system's own browser engine, plus hotkeys that also work during a game.
use crate::settings::Shortcut;
use crate::{APP_NAME, server::{App, press_from_afar}};
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::WindowBuilder;
use wry::WebViewBuilder;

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

/// The shortcuts we got from the system.
struct Grabbed {
    manager: GlobalHotKeyManager,
    held: HashMap<u32, (HotKey, String)>,
    /// what they were made from
    from: Option<BTreeMap<String, Shortcut>>,
}

impl Grabbed {
    fn new(manager: GlobalHotKeyManager) -> Self {
        Self { manager, held: HashMap::new(), from: None }
    }

    /// Asks for other keys when the settings changed. None at all while the user is choosing new ones.
    fn follow(&mut self, app: &App) {
        let s = app.engine.store.get();
        let mut wanted = if app.keys.paused() { BTreeMap::new() } else { s.shortcuts.clone() };
        wanted.retain(|action, k| !k.keys.is_empty() && (s.advanced || !action.starts_with("scene:")));
        if self.from.as_ref() == Some(&wanted) {
            return;
        }
        // only what changed: on Linux each one takes a moment
        let mut asked: HashMap<u32, (HotKey, String)> =
            wanted.iter().filter_map(|(action, k)| k.keys.parse::<HotKey>().ok().map(|key| (key.id(), (key, action.clone())))).collect();
        self.held.retain(|id, held| {
            let stays = asked.remove(id).map(|(_, action)| held.1 = action).is_some();
            if !stays {
                let _ = self.manager.unregister(held.0);
            }
            stays
        });
        // another program may already have it
        self.held.extend(asked.into_iter().filter(|(_, (key, _))| self.manager.register(*key).is_ok()));
        *app.keys.everywhere.lock().unwrap() = self.held.values().map(|h| h.1.clone()).collect();
        self.from = Some(wanted);
    }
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

    // Wayland doesn't pass keys on to programs in the background; there the page listens while it has focus
    let mut keys = if std::env::var_os("WAYLAND_DISPLAY").is_some() { None } else { GlobalHotKeyManager::new().ok() }.map(Grabbed::new);
    #[cfg(target_os = "macos")]
    let menu = menu().inspect_err(|e| eprintln!("menu: {e}")).ok();
    events.run(move |event, _, flow| {
        let _ = &window;
        #[allow(unused_mut)]
        let mut asked = matches!(event, Event::WindowEvent { event: WindowEvent::CloseRequested, .. });
        #[cfg(target_os = "macos")]
        while let Ok(e) = muda::MenuEvent::receiver().try_recv() {
            asked |= menu.as_ref().is_some_and(|(_, quit)| *quit == e.id);
        }
        *flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(50));
        let app = started.as_ref().ok().map(|(_, app)| app);
        if let (Some(keys), Some((rt, app))) = (&mut keys, started.as_ref().ok()) {
            keys.follow(app);
            while let Ok(e) = GlobalHotKeyEvent::receiver().try_recv() {
                if let Some(action) = keys.held.get(&e.id()).filter(|_| e.state() == HotKeyState::Pressed) {
                    rt.spawn(press_from_afar(app.clone(), action.1.clone()));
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
