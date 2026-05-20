fn main() {
    tauri_build::build();

    // `#[cfg(target_os = ...)]` here refers to the HOST that compiles build.rs,
    // not the TARGET of the final binary. Cross-compiling macOS → Windows would
    // still emit Apple-framework link directives and break the Windows link.
    // CARGO_CFG_TARGET_OS is set by cargo to the *target* OS — use that.
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();

    if target_os == "macos" {
        // Embed Info.plist into the binary's __TEXT,__info_plist section so
        // TCC (Transparency Consent Control) reads the usage description
        // strings when prompting for mic / speech permissions. Without this,
        // the dev binary launched directly (no .app bundle) is rejected by
        // macOS without prompting.
        let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        let plist_path = format!("{}/Info.plist", manifest_dir);
        println!("cargo:rerun-if-changed=Info.plist");
        println!(
            "cargo:rustc-link-arg=-Wl,-sectcreate,__TEXT,__info_plist,{}",
            plist_path
        );

        // Link Apple frameworks needed by the audio + recognizer modules.
        // Without these, class!() can't resolve at runtime → SIGABRT.
        println!("cargo:rustc-link-lib=framework=Speech");
        println!("cargo:rustc-link-lib=framework=AVFoundation");
        println!("cargo:rustc-link-lib=framework=AudioToolbox");
        println!("cargo:rustc-link-lib=framework=CoreAudio");
    }
}
