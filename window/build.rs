fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if let Err(err) = winresource::WindowsResource::new().set_icon("assets/icon.ico").compile() {
        println!("cargo:warning=building without an .exe icon: {err}");
    }
}
