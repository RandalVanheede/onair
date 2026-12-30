//! The app window: a web page in the system's own browser engine, plus hotkeys that also work during a game.
use crate::settings::Shortcut;
use crate::{APP_NAME, server::{App, press_from_afar}};
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tao::dpi::{LogicalPosition, LogicalSize, PhysicalPosition, PhysicalSize};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget};
use tao::window::{ResizeDirection, Window, WindowBuilder, WindowId};
use wry::{WebView, WebViewBuilder};

enum Ask {
    Quit,
    /// from the title bar and edges we draw ourselves
    Frame(WindowId, String),
}

const CONTROLS: LogicalSize<f64> = LogicalSize::new(480.0, 720.0);

/// Fields drop in this order: the page has to go before its window.
struct Pane {
    view: WebView,
    window: Window,
}

impl Pane {
    fn open(target: &EventLoopWindowTarget<Ask>, proxy: &EventLoopProxy<Ask>, window: WindowBuilder, fill: impl FnOnce(WebViewBuilder) -> WebViewBuilder) -> Result<Self, String> {
        #[cfg(target_os = "macos")]
        let window = {
            use tao::platform::macos::WindowBuilderExtMacOS;
            // keeps the system's three round buttons, over our own bar
            window.with_titlebar_transparent(true).with_title_hidden(true).with_fullsize_content_view(true)
        };
        #[cfg(windows)]
        let window = {
            use tao::platform::windows::{IconExtWindows, WindowBuilderExtWindows};
            // the one build.rs puts into the program
            let icon = || tao::window::Icon::from_resource(1, None).ok();
            window.with_window_icon(icon()).with_taskbar_icon(icon())
        };
        let window = window.build(target).map_err(|e| e.to_string())?;
        let (id, proxy) = (window.id(), proxy.clone());
        let page = fill(WebViewBuilder::new().with_background_color((23, 52, 58, 255)).with_ipc_handler(move |m| {
            let _ = proxy.send_event(if m.body() == "quit" { Ask::Quit } else { Ask::Frame(id, m.body().clone()) });
        }));
        #[cfg(target_os = "linux")]
        let view = {
            use tao::platform::unix::WindowExtUnix;
            use wry::WebViewBuilderExtUnix;
            page.build_gtk(window.default_vbox().expect("every tao window has a box"))
        };
        #[cfg(not(target_os = "linux"))]
        let view = page.build(&window);
        Ok(Self { view: view.map_err(|e| e.to_string())?, window })
    }

    fn frame(&self, ask: &str) {
        let edge = match ask {
            "drag" => return drop(self.window.drag_window()),
            "minimize" => return self.window.set_minimized(true),
            "maximize" => return self.window.set_maximized(!self.window.is_maximized()),
            "n" => ResizeDirection::North,
            "e" => ResizeDirection::East,
            "s" => ResizeDirection::South,
            "w" => ResizeDirection::West,
            "ne" => ResizeDirection::NorthEast,
            "nw" => ResizeDirection::NorthWest,
            "se" => ResizeDirection::SouthEast,
            "sw" => ResizeDirection::SouthWest,
            _ => return,
        };
        if !self.window.is_maximized() {
            let _ = self.window.drag_resize_window(edge);
        }
    }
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
    let address = started.as_ref().map(|(_, app)| format!("http://127.0.0.1:{}/?key={}", app.port, app.key)).map_err(|e| {
        eprintln!("{e}");
        e.replace('&', "&amp;").replace('<', "&lt;")
    });
    // side by side when both fit; without a screen size the system finds a place
    let room = events.primary_monitor().map(|m| (m.position().to_logical::<f64>(m.scale_factor()), m.size().to_logical::<f64>(m.scale_factor())));
    let width = room.map_or(1080.0, |(_, size)| (size.width - CONTROLS.width - 48.0).clamp(760.0, 1080.0));
    let mut window = WindowBuilder::new()
        .with_title(APP_NAME)
        .with_inner_size(LogicalSize::new(width, 720.0))
        .with_min_inner_size(LogicalSize::new(760.0, 480.0))
        // the page with the error has no buttons of its own
        .with_decorations(cfg!(target_os = "macos") || address.is_err());
    let mut beside = None;
    if let Some((at, size)) = room {
        let (x, y) = (at.x + ((size.width - width - CONTROLS.width - 16.0) / 2.0).max(0.0), at.y + ((size.height - 720.0) / 2.0).max(0.0));
        window = window.with_position(LogicalPosition::new(x, y));
        beside = Some(LogicalPosition::new((x + width + 16.0).min(at.x + size.width - CONTROLS.width), y));
    }
    let main = Pane::open(&events, &proxy, window, |page| match &address {
        Ok(url) => page.with_url(url),
        Err(text) => page.with_html(format!(
            "<body style='background:#17343a;color:#f2f5ee;font:18px system-ui;padding:40px'><h1>{APP_NAME} could not start</h1><p>{text}</p>"
        )),
    })
    .expect("the window with the picture can open");
    let mut controls: Option<Pane> = None;
    let mut give_up = false;
    let mut last: Option<(PhysicalPosition<i32>, PhysicalSize<u32>)> = None; // where the controls were when they closed

    // Wayland doesn't pass keys on to programs in the background; there the page listens while it has focus
    let mut keys = if std::env::var_os("WAYLAND_DISPLAY").is_some() { None } else { GlobalHotKeyManager::new().ok() }.map(Grabbed::new);
    #[cfg(target_os = "macos")]
    let menu = menu().inspect_err(|e| eprintln!("menu: {e}")).ok();
    events.run(move |event, target, flow| {
        #[allow(unused_mut)]
        let mut asked = matches!(event, Event::WindowEvent { window_id, event: WindowEvent::CloseRequested, .. } if window_id == main.window.id());
        #[cfg(target_os = "macos")]
        while let Ok(e) = muda::MenuEvent::receiver().try_recv() {
            asked |= menu.as_ref().is_some_and(|(_, quit)| *quit == e.id);
        }
        *flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(50));
        let app = started.as_ref().ok().map(|(_, app)| app);
        let mut close = matches!(event, Event::WindowEvent { window_id, event: WindowEvent::CloseRequested, .. } if window_id != main.window.id());
        if let Event::UserEvent(Ask::Frame(id, ask)) = &event {
            let ours = *id == main.window.id();
            match (ask.as_str(), &controls) {
                ("close", _) => if ours { asked = true } else { close = true },
                (ask, _) if ours => main.frame(ask),
                (ask, Some(pane)) => pane.frame(ask),
                _ => {}
            }
        }
        if let (Some(app), Ok(url)) = (app, &address) {
            if close {
                if let Err(e) = app.engine.store.change(|s| s.controls_open = false) {
                    eprintln!("{e}");
                }
            }
            let s = app.engine.store.get();
            // the first choice is made in the main window
            let wanted = s.controls_apart && s.controls_open && s.mode.is_some();
            if wanted && controls.is_none() && !give_up {
                let mut window = WindowBuilder::new()
                    .with_title(format!("{APP_NAME} controls"))
                    .with_inner_size(CONTROLS)
                    .with_min_inner_size(LogicalSize::new(360.0, 400.0))
                    .with_decorations(cfg!(target_os = "macos"));
                if let Some((at, size)) = last {
                    window = window.with_position(at).with_inner_size(size);
                } else if let Some(at) = beside {
                    window = window.with_position(at);
                }
                match Pane::open(target, &proxy, window, |page| page.with_url(format!("{url}&part=controls"))) {
                    Ok(pane) => controls = Some(pane),
                    // a stream may be running, so go on with one window
                    Err(e) => {
                        eprintln!("controls: {e}");
                        give_up = app.engine.store.change(|s| s.controls_apart = false).is_err();
                    }
                }
            } else if let Some(pane) = controls.take_if(|_| !wanted) {
                last = pane.window.outer_position().ok().map(|at| (at, pane.window.inner_size()));
            }
        }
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
                main.window.set_minimized(false);
                main.window.set_focus();
                let _ = main.view.evaluate_script("askQuit()");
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
