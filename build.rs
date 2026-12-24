fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows") {
        let mut r = winresource::WindowsResource::new();
        r.set_icon("assets/icon.ico").set("FileDescription", "HexaGrid spreadsheet").set("ProductName", "HexaGrid");
        r.compile().expect("the icon can be embedded");
    }
}
