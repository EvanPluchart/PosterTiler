fn main() {
    println!("cargo:rerun-if-changed=logo/postertiler.ico");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        // GPUI prend l'icône de la fenêtre dans la ressource n° 1.
        winresource::WindowsResource::new()
            .set_icon_with_id("logo/postertiler.ico", "1")
            .set("ProductName", "PosterTiler")
            .set("FileDescription", "PosterTiler")
            .compile()
            .expect("icône de l'application");
    }
}
