fn main() {
    #[cfg(windows)]
    embed_resource::compile("assets/rdm.rc", embed_resource::NONE);
    println!("cargo:rerun-if-changed=assets/rdm.rc");
    println!("cargo:rerun-if-changed=assets/rdm.ico");
}
