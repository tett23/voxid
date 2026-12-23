//! Linker options that keep the build path and symbol name hashes out of `Voxid.driver`
//! (docs/adr/0248-skip-reinstalling-identical-hal-driver.md).

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        // Without this, the install name is the absolute path of the library under `target/`.
        println!("cargo:rustc-cdylib-link-arg=-Wl,-install_name,@rpath/Voxid");
        // Local symbol names contain hashes that change with the version and code of `voxid-shm`.
        println!("cargo:rustc-cdylib-link-arg=-Wl,-x");
    }
}
