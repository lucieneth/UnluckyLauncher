fn main() {
    windows();
}

#[cfg(windows)]
fn windows() {
    let mut res = winresource::WindowsResource::new();
    res.set_icon("../../package/windows.ico");
    res.compile().unwrap();

    // The main (UI) thread gets a 1 MiB stack by default on Windows. Unoptimized
    // builds overflow it while rendering the skins page, so ask for 8 MiB.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/STACK:8388608");
    }
}

#[cfg(not(windows))]
fn windows() {}
