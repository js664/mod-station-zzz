fn main() {
    println!("cargo:rerun-if-changed=assets/modstation.rc");
    println!("cargo:rerun-if-changed=assets/modstation.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("assets/modstation.rc", embed_resource::NONE)
            .manifest_required()
            .expect("compile Mod Station Windows icon");
    }
}
