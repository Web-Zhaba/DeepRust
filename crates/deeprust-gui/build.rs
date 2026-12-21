use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=deeprust.rc");
    println!("cargo:rerun-if-changed=../../assets/deeprust.ico");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows")
        || env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc")
    {
        return;
    }

    let Some(rc_exe) = find_rc_exe() else {
        println!("cargo:warning=Windows rc.exe not found; skipping embedded icon resource");
        return;
    };

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let res_path = out_dir.join("deeprust.res");
    let status = Command::new(&rc_exe)
        .args(["/nologo", "/fo"])
        .arg(&res_path)
        .arg("deeprust.rc")
        .status();

    match status {
        Ok(st) if st.success() && res_path.exists() => {
            println!("cargo:rustc-link-arg-bins={}", res_path.display());
        }
        Ok(st) => {
            println!("cargo:warning=rc.exe exited with {st}; skipping embedded icon resource");
        }
        Err(e) => {
            println!("cargo:warning=failed to run rc.exe ({e}); skipping embedded icon resource");
        }
    }
}

fn find_rc_exe() -> Option<PathBuf> {
    if let Ok(out) = Command::new("where").arg("rc.exe").output() {
        if out.status.success() {
            if let Some(line) = String::from_utf8_lossy(&out.stdout).lines().next() {
                let p = PathBuf::from(line.trim());
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    let kits = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let entries = std::fs::read_dir(kits).ok()?;
    let mut versions: Vec<(Vec<u32>, PathBuf)> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .filter_map(|p| {
            let name = p.file_name()?.to_str()?;
            let parts = parse_sdk_version(name)?;
            Some((parts, p))
        })
        .collect();
    versions.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    let arch_order = sdk_arch_order();
    for (_, ver) in versions {
        for arch in arch_order {
            let cand = ver.join(arch).join("rc.exe");
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

fn parse_sdk_version(name: &str) -> Option<Vec<u32>> {
    let mut parts = Vec::new();
    for seg in name.split('.') {
        parts.push(seg.parse::<u32>().ok()?);
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts)
    }
}

fn sdk_arch_order() -> &'static [&'static str] {
    match env::consts::ARCH {
        "aarch64" => &["arm64", "x64", "x86"],
        "x86" => &["x86", "x64", "arm64"],
        _ => &["x64", "arm64", "x86"],
    }
}
