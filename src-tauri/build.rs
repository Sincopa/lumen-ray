fn main() {
    if std::env::var("PROFILE").as_deref() == Ok("release") && tauri_build::is_dev() {
        panic!("Release frontend is not embedded. Build with `tauri build` or `cargo build --release --features tauri/custom-protocol`.");
    }
    let built_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("Build clock predates the Unix epoch");
    println!("cargo:rustc-env=LUMEN_BUILD_ID={}", built_at.as_millis());
    tauri_build::build()
}
