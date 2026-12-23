fn main() {
    println!("cargo:rerun-if-changed=ui/icons/app.rc");
    println!("cargo:rerun-if-changed=ui/icons/dictation.ico");
    embed_resource::compile("ui/icons/app.rc", embed_resource::NONE)
        .manifest_required()
        .expect("Failed to embed the Windows application icon");
}
