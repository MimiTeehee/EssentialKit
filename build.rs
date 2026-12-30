//! Embeds the icon and version details into the Windows executable.

fn main() {
    println!("cargo:rerun-if-changed=assets/rumble.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winresource::WindowsResource::new();
        resource
            .set_icon("assets/rumble.ico")
            .set("ProductName", "EssentialKit")
            .set("FileDescription", "EssentialKit FL Studio drumkit studio");
        if let Err(error) = resource.compile() {
            println!("cargo:warning=the .exe will have no icon or version details: {error}");
        }
    }
}
