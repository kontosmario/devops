fn main() {
    tauri_build::build();

    // On macOS, embed Info.plist into the binary's __TEXT,__info_plist section
    // so TCC (Transparency Consent Control) reads the usage description strings
    // when prompting for mic / speech permissions. Without this, the dev binary
    // launched directly (no .app bundle) is rejected by macOS without prompting.
    #[cfg(target_os = "macos")]
    {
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
