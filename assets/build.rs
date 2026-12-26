// The icon, the version info and the manifest inside every .exe. Each app's Cargo.toml points here.
fn main() {
    let exe = std::env::var("CARGO_PKG_NAME").unwrap();
    // "Fast Files - a fast file explorer …": the part before the dash is the app's name
    let description = std::env::var("CARGO_PKG_DESCRIPTION").unwrap();
    let name = description.split(" - ").next().unwrap();
    let assets = "../../assets";
    println!("cargo:rerun-if-changed={assets}/icons/{exe}.ico");
    println!("cargo:rerun-if-changed={assets}/app.manifest");
    let mut res = winresource::WindowsResource::new();
    res.set_icon(&format!("{assets}/icons/{exe}.ico"))
        .set_manifest_file(&format!("{assets}/app.manifest"))
        .set("ProductName", name)
        .set("FileDescription", name) // the name in "Open with"
        .set("CompanyName", "Akulav")
        .set("LegalCopyright", "Made by Akulav");
    res.compile().expect("could not embed the icon and manifest");
}
