fn main() {
    bundle_taskbar();
    println!("cargo:rerun-if-changed=lang");
    let config = slint_build::CompilerConfiguration::new()
        .with_bundled_translations("lang")
        .with_style("fluent-light".into())
        .embed_resources(slint_build::EmbedResourcesKind::EmbedFiles);
    slint_build::compile_with_config("ui/app.slint", config).unwrap();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let svg =
            resvg::usvg::Tree::from_data(include_bytes!("assets/logo.svg"), &Default::default())
                .unwrap();
        let mut icon = resvg::tiny_skia::Pixmap::new(256, 256).unwrap();
        resvg::render(
            &svg,
            resvg::tiny_skia::Transform::from_scale(2., 2.),
            &mut icon.as_mut(),
        );
        let path = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("app.ico");
        image::save_buffer(&path, icon.data(), 256, 256, image::ColorType::Rgba8).unwrap();
        winresource::WindowsResource::new()
            .set_icon(path.to_str().unwrap())
            .set_manifest(include_str!("assets/app.manifest"))
            .set("ProductName", "Boom 桌面")
            .set("FileDescription", "Boom 桌面图标整理")
            .compile()
            .unwrap();
    }
}

fn bundle_taskbar() {
    for path in ["taskbar/Cargo.toml", "taskbar/Cargo.lock", "taskbar/src"] {
        println!("cargo:rerun-if-changed={path}");
    }
    // Separate target directory avoids re-entering the parent Cargo build lock.
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let target = std::env::var("TARGET").unwrap();
    let status = std::process::Command::new(std::env::var_os("CARGO").unwrap())
        .args([
            "build",
            "--locked",
            "--release",
            "--manifest-path",
            "taskbar/Cargo.toml",
            "--target",
            &target,
            "--target-dir",
        ])
        .arg(out.join("component"))
        .status()
        .expect("build taskbar");
    assert!(status.success(), "taskbar build failed");
    std::fs::copy(
        out.join("component")
            .join(target)
            .join("release/boom-taskbar.exe"),
        out.join("boom-taskbar.exe"),
    )
    .unwrap();
}
