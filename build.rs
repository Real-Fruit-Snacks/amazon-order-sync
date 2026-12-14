// A Windows build must carry the product icon, manifest and version.
fn main() {
    println!("cargo:rerun-if-changed=tray/app.rc");
    println!("cargo:rerun-if-changed=tray/app.ico");
    println!("cargo:rerun-if-changed=tray/app.manifest");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let v = env!("CARGO_PKG_VERSION");
    let parts: Vec<&str> = v.split(['.', '-']).take(3).collect();
    let commas = format!("{},{},{},0", parts[0], parts[1], parts[2]);
    let defs = [format!("AOS_VERSION_COMMAS={}", commas), format!("AOS_VERSION_STR=\"{}\"", v)];
    embed_resource::compile("tray/app.rc", &defs).manifest_required().expect("compile Windows icon, manifest and version");
}
