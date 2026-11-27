fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        cc::Build::new()
            .file("src/lens_shim.c")
            .flag("-Wno-deprecated-declarations")
            .compile("maclean_lens_shim");
        println!("cargo:rerun-if-changed=src/lens_shim.c");
        println!("cargo:rustc-link-lib=framework=CoreServices");
        println!("cargo:rustc-link-lib=framework=CoreFoundation");

        // XPC is a sub-library of the SDK (`usr/lib/system/libxpc.tbd`), not of
        // `usr/lib`, so the linker needs that directory on its search path.
        if let Ok(output) = std::process::Command::new("xcrun")
            .arg("--show-sdk-path")
            .output()
        {
            let sdk = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if !sdk.is_empty() {
                println!("cargo:rustc-link-search=native={}/usr/lib/system", sdk);
            }
        }
    }
}
