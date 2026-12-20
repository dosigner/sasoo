fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("TARGET").as_deref() == Ok("x86_64-pc-windows-msvc")
        && std::env::var_os("CARGO_FEATURE_PDF_XBERG_NATIVE").is_some()
    {
        // The isolated PDF child shares the server image but never uses desktop APIs.
        // Loading them at startup requires a desktop even on a headless CI worker.
        println!("cargo:rustc-link-arg=delayimp.lib");
        for dll in ["shell32", "user32", "userenv", "combase"] {
            println!("cargo:rustc-link-arg=/DELAYLOAD:{dll}.dll");
        }
    }
}
