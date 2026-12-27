//! Gives curvexa.exe the Curvexa logo as its Windows file icon and its manifest, with either
//! toolchain (windres for GNU, rc.exe for MSVC, found by embed-resource).
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

fn main() {
    println!("cargo:rerun-if-changed=curvexa.rc");
    println!("cargo:rerun-if-changed=curvexa.manifest");
    println!("cargo:rerun-if-changed=../../assets/curvexa.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    // A missing resource compiler leaves the exe without a file icon, not unbuildable.
    if let Err(e) = embed_resource::compile("curvexa.rc", embed_resource::NONE).manifest_optional() {
        println!("cargo:warning=no file icon for curvexa.exe: {e}");
    }
}
