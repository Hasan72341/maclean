fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        cc::Build::new()
            .file("src/lens_shim.c")
            .flag("-Wno-deprecated-declarations")
            .compile("maclean_lens_shim");
        println!("cargo:rerun-if-changed=src/lens_shim.c");
        println!("cargo:rustc-link-lib=framework=CoreServices");
        println!("cargo:rustc-link-lib=framework=CoreFoundation");
    }
}
