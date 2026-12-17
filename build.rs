use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/swatchlight.rc");
    println!("cargo:rerun-if-changed=assets/icon.ico");

    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    let res_path = out_dir.join("swatchlight_res.o");
    let manifest_dir =
        PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));

    // WinLibs' windres is present on the build PC. On machines without a resource
    // compiler the app still builds; it just falls back to the runtime window icon.
    let status = Command::new("windres")
        .current_dir(&manifest_dir)
        .args([
            "--input",
            "assets/swatchlight.rc",
            "--output-format=coff",
            "--output",
        ])
        .arg(&res_path)
        .status();

    match status {
        Ok(s) if s.success() => {
            println!("cargo:rustc-link-arg={}", res_path.display());
        }
        Ok(s) => {
            println!("cargo:warning=windres exited with {s}; building without embedded resources")
        }
        Err(e) => println!(
            "cargo:warning=could not run windres ({e}); building without embedded resources"
        ),
    }
}
