// Stamps the build time into the app, so an old copy can be told from a new one.
fn main() {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    println!("cargo:rustc-env=BUILT={now}");
    for path in ["src", "ui", "Cargo.toml"] {
        println!("cargo:rerun-if-changed={path}");
    }
}
