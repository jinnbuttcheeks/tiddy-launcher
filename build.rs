//! Gives the Windows programs their icon.

fn main() {
    println!("cargo:rerun-if-changed=assets/tiddy.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut resource = winresource::WindowsResource::new();
    resource.set_icon("assets/tiddy.ico");
    // Without the Windows resource compiler the programs still build; they
    // only lack their icon, and the build says so.
    if let Err(error) = resource.compile() {
        println!("cargo:warning=The icon was not added: {error}");
    }
}
