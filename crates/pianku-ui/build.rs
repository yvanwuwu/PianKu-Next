fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=resources/pianku.rc");
    println!("cargo:rerun-if-changed=assets/icon.ico");

    #[cfg(target_os = "windows")]
    {
        embed_resource::compile("resources/pianku.rc", embed_resource::NONE)
            .manifest_required()
            .unwrap();
    }
}
