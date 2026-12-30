fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=../../packaging/icons/RiboTran.ico");
        println!("cargo:rerun-if-changed=ribotran.rc");
        embed_resource::compile("ribotran.rc", embed_resource::NONE)
            .manifest_required()
            .expect("embed the RiboTran application icon");
    }
}
