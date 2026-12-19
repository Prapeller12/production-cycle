// A normal server build reads the deployable frontend from its installation.
// Personal and standalone editions bundle the very same browser resources.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var_os("CARGO_FEATURE_TEST_EDITION").is_none() { return; }
    for file in ["../frontend", "../scripts/browser/prepare-assets.cjs", "../scripts/browser/embed-test.cjs"] {
        println!("cargo:rerun-if-changed={file}");
    }
    let result = std::process::Command::new("node")
        .arg("../scripts/browser/embed-test.cjs")
        .arg(std::env::var_os("OUT_DIR").expect("Cargo OUT_DIR"))
        .status().expect("Node.js is required to package the local test EXE");
    assert!(result.success(), "Failed to package local browser resources");
}
