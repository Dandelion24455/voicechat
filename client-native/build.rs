use std::{env, fs, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=vendor/speexdsp");
    let mut echo = cc::Build::new();
    echo.include("vendor/speexdsp/include")
        .define("FLOATING_POINT", None)
        .define("USE_SMALLFT", None)
        .define("EXPORT", Some(""))
        .warnings(false);
    if echo.get_compiler().is_like_msvc() {
        echo.flag("/std:c11");
    }
    for name in ["mdf", "smallft", "fftwrap"] {
        echo.file(format!("vendor/speexdsp/src/{name}.c"));
    }
    echo.compile("puff_echo");
    println!("cargo:rerun-if-changed=vendor/rnnoise");
    let mut c = cc::Build::new();
    c.include("vendor/rnnoise/include")
        .define("_USE_MATH_DEFINES", None)
        .warnings(false);
    if c.get_compiler().is_like_msvc() {
        c.flag("/std:c11");
    }
    for src in [
        "denoise", "rnn", "rnn_data", "pitch", "kiss_fft", "celt_lpc",
    ] {
        c.file(format!("vendor/rnnoise/src/{src}.c"));
    }
    c.compile("puff_rnnoise");
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("TARGET").unwrap() != "x86_64-pc-windows-msvc" {
        return;
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let version = env!("CARGO_PKG_VERSION");
    let numbers = format!(
        "{},{},{},0",
        env!("CARGO_PKG_VERSION_MAJOR"),
        env!("CARGO_PKG_VERSION_MINOR"),
        env!("CARGO_PKG_VERSION_PATCH")
    );
    let script = format!(
        r#"1 VERSIONINFO
FILEVERSION {numbers}
PRODUCTVERSION {numbers}
FILEOS 0x40004
FILETYPE 1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "ProductName", "Puff\0"
      VALUE "FileDescription", "Puff Windows Client\0"
      VALUE "OriginalFilename", "puff.exe\0"
      VALUE "ProductVersion", "{version}\0"
      VALUE "FileVersion", "{version}\0"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x0409, 1200
  END
END
"#
    );
    fs::write(out.join("version.rc"), script).unwrap();
    let status = Command::new("rc.exe")
        .current_dir(&out)
        .args(["/nologo", "/fo", "version.res", "version.rc"])
        .status()
        .expect("Run from Developer PowerShell with Windows SDK rc.exe");
    assert!(
        status.success(),
        "Windows version resource compilation failed"
    );
    println!(
        "cargo:rustc-link-arg-bin=puff={}",
        out.join("version.res").display()
    );
}
