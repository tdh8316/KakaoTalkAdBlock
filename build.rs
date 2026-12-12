fn main() {
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=assets/app.ico");
        println!("cargo:rerun-if-changed=assets/app.rc");
        embed_resource::compile_for(
            "assets/app.rc",
            [env!("CARGO_PKG_NAME")],
            embed_resource::NONE,
        )
        .manifest_required()
        .expect("compile GUI icon");
    }
}
