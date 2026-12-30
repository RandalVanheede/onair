#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod alerts;
mod art;
mod encoder;
mod engine;
#[cfg(target_os = "macos")]
mod mac_capture;
mod mix;
mod overlay;
mod phone;
mod server;
mod settings;
mod sound;
mod sources;
mod sprite;
mod stream;
mod tips;
mod twitch;
mod update;
#[cfg(feature = "window")]
mod window;

use std::path::PathBuf;
use std::sync::Arc;

pub const APP_NAME: &str = "Onair";
const PORT: u16 = 8790; // fixed, so links in chat bots keep working

fn data_dir() -> Result<PathBuf, String> {
    let var = |n: &str| std::env::var_os(n).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(dir) = var("ONAIR_DATA") {
        return Ok(dir);
    }
    let home = || var("HOME").ok_or("No home folder found.");
    Ok(if cfg!(windows) {
        var("APPDATA").ok_or("No app data folder found.")?.join(APP_NAME)
    } else if cfg!(target_os = "macos") {
        home()?.join("Library/Application Support").join(APP_NAME)
    } else {
        match var("XDG_DATA_HOME") {
            Some(d) => d,
            None => home()?.join(".local/share"),
        }
        .join("onair")
    })
}

/// Installed copies bring their own GStreamer next to the program.
fn use_bundled_gstreamer() {
    let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(PathBuf::from)) else { return };
    for lib in [dir.join("gstreamer-1.0"), dir.join("../Frameworks/gstreamer-1.0")] {
        if lib.is_dir() {
            // SAFETY: called first in main, before any other thread exists
            unsafe {
                std::env::set_var("GST_PLUGIN_SYSTEM_PATH", &lib);
                std::env::set_var("GIO_MODULE_DIR", lib.join("../gio-modules"));
            }
        }
    }
}

fn start() -> Result<(tokio::runtime::Runtime, Arc<server::App>), String> {
    gstreamer::init().map_err(|e| format!("The video part of the app is missing: {e}"))?;
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().map_err(|e| e.to_string())?;
    let listener = rt
        .block_on(tokio::net::TcpListener::bind(("127.0.0.1", PORT)))
        .map_err(|_| format!("{APP_NAME} is already open. Look for its window."))?;
    let store = settings::Store::open(data_dir()?).map_err(|e| format!("Your settings can't be opened: {e}"))?;
    update::clean_up(&store.dir);
    let engine = engine::Engine::start(Arc::new(store), rt.handle().clone())?;
    let twitch = Arc::new(twitch::Twitch::new(&engine.store.dir));
    let key = std::env::var("ONAIR_KEY").ok().filter(|k| k.len() >= 16).unwrap_or_else(settings::random_key);
    let app = server::App::new(engine.clone(), twitch.clone(), key, PORT);
    let _in = rt.enter();
    twitch.listen(engine);
    let router = server::router(app.clone());
    rt.spawn(async move { axum::serve(listener, router).await });
    rt.spawn(server::run_remote(app.clone()));
    let a = app.clone();
    rt.spawn(async move { a.tips.run(a.engine.clone()).await });
    drop(_in);
    Ok((rt, app))
}

fn main() {
    use_bundled_gstreamer();
    let started = start();
    #[cfg(feature = "window")]
    window::run(started);
    #[cfg(not(feature = "window"))]
    match started {
        Ok((rt, app)) => {
            println!("http://127.0.0.1:{PORT}/?key={}", app.key);
            rt.block_on(std::future::pending::<()>());
        }
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}
