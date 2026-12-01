fn main() {
    let built = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    println!("cargo:rustc-env=APTEXT_BUILD_TIME={built}");
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=../frontend");
    println!("cargo:rerun-if-changed=icons/icon.ico");
    tauri_build::build()
}
