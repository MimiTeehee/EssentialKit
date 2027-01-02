//! Embeds the icon and version details into the Windows executable and precompiles HLSL shaders.

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn find_kit_tool(name: &str) -> Option<PathBuf> {
    if let Ok(out) = Command::new(name).arg("/?").output() {
        if out.status.success() || !out.stdout.is_empty() || !out.stderr.is_empty() {
            return Some(PathBuf::from(name));
        }
    }
    let kits_dir = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    if let Ok(entries) = std::fs::read_dir(kits_dir) {
        let mut candidates: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path().join("x64").join(name))
            .filter(|p| p.is_file())
            .collect();
        candidates.sort();
        if let Some(best) = candidates.pop() {
            return Some(best);
        }
    }
    None
}

fn compile_hlsl(fxc: &Path, src: &Path, entry: &str, profile: &str, out: &Path) {
    let output = Command::new(fxc)
        .arg("/nologo")
        .arg("/O3")
        .arg("/T")
        .arg(profile)
        .arg("/E")
        .arg(entry)
        .arg("/Fo")
        .arg(out)
        .arg(src)
        .output()
        .unwrap_or_else(|e| panic!("failed to run fxc for {}:{entry}: {e}", src.display()));
    if !output.status.success() || !out.is_file() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        panic!(
            "fxc failed ({}) compiling {}:{entry} ({profile})\nstdout:\n{stdout}\nstderr:\n{stderr}",
            output.status,
            src.display()
        );
    }
}

fn main() {
    println!("cargo:rerun-if-changed=assets/rumble.ico");
    println!("cargo:rerun-if-changed=src/shaders/egui.hlsl");
    println!("cargo:rerun-if-changed=src/shaders/liquid_glass.hlsl");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon("assets/rumble.ico")
        .set("ProductName", "EssentialKit")
        .set("FileDescription", "EssentialKit FL Studio drumkit studio");
    if let Err(error) = resource.compile() {
        println!("cargo:warning=the .exe will have no icon or version details: {error}");
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let fxc = find_kit_tool("fxc.exe").expect(
        "fxc.exe not found in PATH or Windows Kits\\10\\bin\\*\\x64; required to precompile HLSL shaders",
    );

    let egui_hlsl = manifest_dir.join("src").join("shaders").join("egui.hlsl");
    let glass_hlsl = manifest_dir
        .join("src")
        .join("shaders")
        .join("liquid_glass.hlsl");

    compile_hlsl(&fxc, &egui_hlsl, "vs_main", "vs_4_0", &out_dir.join("egui_vs.cso"));
    compile_hlsl(&fxc, &egui_hlsl, "ps_main", "ps_4_0", &out_dir.join("egui_ps.cso"));
    compile_hlsl(
        &fxc,
        &glass_hlsl,
        "vs_main",
        "vs_4_0",
        &out_dir.join("liquid_glass_vs.cso"),
    );
    compile_hlsl(
        &fxc,
        &glass_hlsl,
        "ps_main",
        "ps_4_0",
        &out_dir.join("liquid_glass_ps.cso"),
    );
}
