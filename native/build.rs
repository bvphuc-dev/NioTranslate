use std::{
    env,
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const RC_FILE: &str = "niotranslate-app.rc";
const ICON_FILE: &str = "niotranslate-cat-01.ico";
const MANIFEST_FILE: &str = "niotranslate-native.manifest";

fn configured(name: &str) -> Option<OsString> {
    env::var_os(name).filter(|value| !value.is_empty())
}

fn compile_msvc(assets: &Path, output: &Path) -> io::Result<Output> {
    let compiler = configured("RC").unwrap_or_else(|| "rc.exe".into());
    Command::new(compiler)
        .current_dir(assets)
        .arg("/nologo")
        .arg("/fo")
        .arg(output)
        .arg(RC_FILE)
        .output()
}

fn compile_gnu(assets: &Path, output: &Path) -> io::Result<Output> {
    let run = |compiler: &std::ffi::OsStr| {
        Command::new(compiler)
            .current_dir(assets)
            .args(["--input", RC_FILE, "--output-format", "coff", "--output"])
            .arg(output)
            .output()
    };
    if let Some(compiler) = configured("WINDRES") {
        return run(&compiler);
    }

    let result = run("windres".as_ref());
    if result.as_ref().err().map(io::Error::kind) != Some(io::ErrorKind::NotFound) {
        return result;
    }
    let target = env::var("TARGET").unwrap_or_default();
    let prefix = match target.as_str() {
        "x86_64-pc-windows-gnu" => "x86_64-w64-mingw32-windres",
        "i686-pc-windows-gnu" => "i686-w64-mingw32-windres",
        _ => return result,
    };
    run(prefix.as_ref())
}

fn main() {
    println!("cargo:rerun-if-changed=assets/{RC_FILE}");
    println!("cargo:rerun-if-changed=assets/{ICON_FILE}");
    println!("cargo:rerun-if-changed=assets/{MANIFEST_FILE}");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    println!("cargo:rerun-if-env-changed=RC");
    println!("cargo:rerun-if-env-changed=WINDRES");

    let assets = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("Cargo manifest dir"))
        .join("assets");
    let icon = assets.join(ICON_FILE);
    assert!(
        fs::metadata(&icon).is_ok_and(|entry| entry.is_file()),
        "Missing approved native app icon: {}",
        icon.display()
    );
    assert!(assets.join(MANIFEST_FILE).is_file(), "Missing native compatibility manifest");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output directory"));
    let env_name = env::var("CARGO_CFG_TARGET_ENV").expect("Cargo target environment");
    let (resource, result) = match env_name.as_str() {
        "msvc" => {
            // Resource ID 1 already supplies the complete process manifest.
            println!("cargo:rustc-link-arg-bin=niotranslate-native=/MANIFEST:NO");
            let path = out.join("niotranslate-app.res");
            let result = compile_msvc(&assets, &path);
            (path, result)
        }
        "gnu" | "gnullvm" => {
            let path = out.join("niotranslate-app-icon.o");
            let result = compile_gnu(&assets, &path);
            (path, result)
        }
        other => panic!("Unsupported Windows resource linker: {other}"),
    };
    let result = result.unwrap_or_else(|error| {
        panic!("Cannot run the Windows resource compiler ({env_name}); activate the Windows SDK or set RC/WINDRES: {error}")
    });
    assert!(
        result.status.success(),
        "Compiling the approved app icon failed ({})\n{}\n{}",
        result.status,
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    println!(
        "cargo:rustc-link-arg-bin=niotranslate-native={}",
        resource.display()
    );
}
