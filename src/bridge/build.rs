// Puts the version information (tidal-phone-bridge.rc) into the exe.
fn main() {
    println!("cargo:rerun-if-changed=tidal-phone-bridge.rc");
    embed_resource::compile("tidal-phone-bridge.rc", embed_resource::NONE)
        .manifest_optional()
        .expect("compiling tidal-phone-bridge.rc");
}
