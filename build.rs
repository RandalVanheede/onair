// Stamps the build time into the app, so an old copy can be told from a new one, and gives onair.exe its icon and name.
fn main() {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    println!("cargo:rustc-env=BUILT={now}");
    for path in ["src", "ui", "Cargo.toml"] {
        println!("cargo:rerun-if-changed={path}");
    }
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=assets/onair.ico");
        let mut about = winresource::WindowsResource::new();
        about.set_icon("assets/onair.ico").set("ProductName", "Onair").set("FileDescription", "Onair");
        about.compile().expect("the icon goes into onair.exe");
    }
}
