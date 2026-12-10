fn main() {
    println!("cargo:rerun-if-changed=assets/looked.rc");
    println!("cargo:rerun-if-changed=assets/looked.manifest");
    println!("cargo:rerun-if-changed=assets/looked.ico");
    // Resources (icon + manifest) are compiled only when building on Windows for Windows.
    let target_windows = std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows");
    if target_windows && cfg!(windows) {
        embed_resource::compile("assets/looked.rc", embed_resource::NONE).manifest_required().unwrap();
    }
}
