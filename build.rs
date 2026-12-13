fn main() {
    #[cfg(windows)]
    {
        use std::{env, fs, path::PathBuf};

        println!("cargo:rerun-if-changed=assets/app.ico");
        println!("cargo:rerun-if-changed=assets/app.rc");
        println!("cargo:rerun-if-changed=LICENSE");
        println!("cargo:rerun-if-env-changed=KAKAOTALK_ADBLOCK_NOTICES");
        let mut defines = vec![
            concat!("APP_VERSION_MAJOR=", env!("CARGO_PKG_VERSION_MAJOR")),
            concat!("APP_VERSION_MINOR=", env!("CARGO_PKG_VERSION_MINOR")),
            concat!("APP_VERSION_PATCH=", env!("CARGO_PKG_VERSION_PATCH")),
            concat!("APP_VERSION_STR=\"", env!("CARGO_PKG_VERSION"), "\""),
        ];
        if let Some(path) = env::var_os("KAKAOTALK_ADBLOCK_NOTICES") {
            let path = PathBuf::from(path);
            println!("cargo:rerun-if-changed={}", path.display());
            // embed-resource adds OUT_DIR to the resource compiler's search path.
            let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
            fs::copy(path, out.join("THIRD-PARTY-NOTICES.txt")).expect("copy dependency notices");
            defines.push("EMBED_THIRD_PARTY_NOTICES");
        }
        embed_resource::compile_for("assets/app.rc", [env!("CARGO_PKG_NAME")], defines)
            .manifest_required()
            .expect("compile Windows resources");
    }
}
