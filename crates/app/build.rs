fn main() {
    let config = slint_build::CompilerConfiguration::new()
        .with_style("fluent".into())
        .with_bundled_translations("translations");
    slint_build::compile_with_config("ui/app.slint", config).expect("Slint build failed");
    println!("cargo:rerun-if-changed=translations");

    let target_windows = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    let host_windows = std::env::var("HOST").is_ok_and(|h| h.contains("windows"));
    if target_windows && host_windows {
        println!("cargo:rerun-if-changed=res");
        embed_resource::compile("res/SMBhelper.rc", embed_resource::NONE)
            .manifest_required()
            .unwrap();
    } else if target_windows {
        // Checking the Windows code from another system (cargo check or clippy with
        // --target x86_64-pc-windows-msvc): the resource compiler needs the Windows SDK headers,
        // so the icon and manifest are left out. Such a build is for checking only; release
        // builds always run on Windows and always get them.
        println!(
            "cargo:warning=Not building on Windows: icon and manifest left out. Use this build for checking only."
        );
    }
}
