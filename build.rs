fn main() {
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
