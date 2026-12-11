fn main() {
    println!("cargo:rerun-if-changed=nook.rc");
    println!("cargo:rerun-if-changed=assets/nook.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("nook.rc", embed_resource::NONE).manifest_optional().unwrap();
    }
}
