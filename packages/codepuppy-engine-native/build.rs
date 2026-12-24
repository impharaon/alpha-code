//! The functions of Node-API live in the program that loads the module, so the linker must not look for them. The module is
//! loaded by its path, so its own name in the file says nothing of the machine that built it.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-cdylib-link-arg=-Wl,-undefined,dynamic_lookup");
        println!("cargo:rustc-cdylib-link-arg=-Wl,-install_name,@rpath/codepuppy-engine-native.node");
    }
}
