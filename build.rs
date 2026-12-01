fn main() {
    println!("cargo:rerun-if-changed=native/capture.h");
    println!("cargo:rerun-if-changed=native/capture_macos.m");
    println!("cargo:rerun-if-changed=native/capture_linux.c");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        let library = pkg_config::Config::new()
            .probe("gstreamer-app-1.0")
            .expect("Install GStreamer and GStreamer app development libraries");
        let mut compiler = cc::Build::new();
        compiler.file("native/capture_linux.c");
        for path in library.include_paths {
            compiler.include(path);
        }
        compiler.compile("precy_capture");
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        cc::Build::new()
            .file("native/capture_macos.m")
            .flag("-fobjc-arc")
            .flag("-mmacosx-version-min=13.0")
            .compile("precy_capture");
        for framework in [
            "ScreenCaptureKit",
            "VideoToolbox",
            "CoreMedia",
            "CoreVideo",
            "Foundation",
            "CoreGraphics",
            "Security",
        ] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
    }
}
