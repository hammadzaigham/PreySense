use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn find_windows_sdk_rc() -> Option<PathBuf> {
    if let Ok(path) = env::var("RC") {
        let p = PathBuf::from(path);
        if p.is_file() {
            return Some(p);
        }
    }
    let kits_bin = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let entries = fs::read_dir(kits_bin).ok()?;
    let mut versions: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path().join("x64").join("rc.exe"))
        .filter(|p| p.is_file())
        .collect();
    versions.sort();
    versions.pop()
}

fn read_const_str(defs_lib_path: &Path, name: &str) -> Option<String> {
    let contents = fs::read_to_string(defs_lib_path).ok()?;
    let prefix = format!("pub const {name}: &str = \"");
    for line in contents.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix(&prefix)
            && let Some(ver) = rest.strip_suffix("\";")
        {
            return Some(ver.to_owned());
        }
    }
    None
}

/// Parses `pub const APP_FILE_VERSION: &str = "...";` from `preysense-defs/src/lib.rs`
/// so 4-part hotfix versions (e.g. `4.0.0.1`) stay in sync with PE `VERSIONINFO`
/// while `Cargo.toml` remains valid 3-part SemVer.
fn read_app_file_version(defs_lib_path: &Path) -> Option<String> {
    read_const_str(defs_lib_path, "APP_FILE_VERSION")
}

/// Parses `pub const APP_VERSION: &str = "...";` from `preysense-defs/src/lib.rs`
/// so 3-part regular releases (`4.0.1`) match `ProductVersion` and `Publish-Release.ps1`.
fn read_app_version(defs_lib_path: &Path) -> Option<String> {
    read_const_str(defs_lib_path, "APP_VERSION")
}

fn rc_escape(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// Parses a Cargo semver string (e.g. `4.0.0`, `4.0.1`, `4.0.0.1`, or `4.0.0-beta.1+sha`)
/// into a 4-part Windows `VERSIONINFO` quad `(major, minor, patch, revision)`.
fn parse_windows_version_quad(version: &str) -> (u16, u16, u16, u16) {
    let core = version.split(['-', '+']).next().unwrap_or(version);
    let mut parts = core.split('.').map(|s| s.parse::<u16>().unwrap_or(0));
    (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    )
}

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let repo_root = manifest_dir
        .join("..")
        .join("..")
        .canonicalize()
        .expect("Failed to locate PreySense repository root");
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());

    let icon_path = repo_root.join("assets").join("appicon.ico");
    let logo_path = repo_root.join("assets").join("predator_neo_logo.svg");
    let app_manifest = manifest_dir.join("res").join("PreySense.manifest");

    let defs_lib_path = repo_root
        .join("crates")
        .join("preysense-defs")
        .join("src")
        .join("lib.rs");

    println!("cargo:rerun-if-changed={}", icon_path.display());
    println!("cargo:rerun-if-changed={}", logo_path.display());
    println!("cargo:rerun-if-changed={}", app_manifest.display());
    println!("cargo:rerun-if-changed={}", defs_lib_path.display());

    // Copy canonical logo SVG into OUT_DIR for compile-time embedding.
    let logo_bytes = fs::read(&logo_path)
        .unwrap_or_else(|e| panic!("Failed to read {}: {e}", logo_path.display()));
    fs::write(out_dir.join("predator_neo_logo.svg"), logo_bytes)
        .expect("Failed to write predator_neo_logo.svg copy");

    // Copy appicon.ico into OUT_DIR for fallback loading tests.
    let icon_bytes = fs::read(&icon_path)
        .unwrap_or_else(|e| panic!("Failed to read {}: {e}", icon_path.display()));
    fs::write(out_dir.join("appicon.ico"), icon_bytes).expect("Failed to write appicon.ico copy");

    let raw_version = read_app_file_version(&defs_lib_path)
        .or_else(|| env::var("CARGO_PKG_VERSION").ok())
        .unwrap_or_else(|| "0.0.0.0".to_owned());
    let (v_maj, v_min, v_pat, v_rev) = parse_windows_version_quad(&raw_version);
    let version_comma = format!("{v_maj},{v_min},{v_pat},{v_rev}");
    let version_dot = format!("{v_maj}.{v_min}.{v_pat}.{v_rev}");
    let app_version = read_app_version(&defs_lib_path).unwrap_or_else(|| version_dot.clone());
    println!("cargo:rerun-if-env-changed=PREYSENSE_GIT_SHA");
    let product_version = match env::var("PREYSENSE_GIT_SHA") {
        Ok(sha) if sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()) => {
            format!("{app_version}+{sha}")
        }
        _ => app_version,
    };

    let manifest_xml = fs::read_to_string(&app_manifest)
        .unwrap_or_else(|e| panic!("Failed to read {}: {e}", app_manifest.display()));
    let manifest_out = out_dir.join("PreySense.manifest");
    let patched_manifest = manifest_xml.replacen(
        r#"assemblyIdentity version="4.0.0.0""#,
        &format!(r#"assemblyIdentity version="{version_dot}""#),
        1,
    );
    fs::write(&manifest_out, patched_manifest).expect("Failed to write PreySense.manifest");

    // Embed icon, VERSIONINFO, and PerMonitorV2 + requireAdministrator manifest into PreySense.exe.
    let rc_content = format!(
        r#"1 ICON "{icon}"
1 24 "{manifest}"
1 VERSIONINFO
FILEVERSION {version_comma}
PRODUCTVERSION {version_comma}
FILEFLAGSMASK 0x3fL
FILEFLAGS 0x0L
FILEOS 0x40004L
FILETYPE 0x1L
FILESUBTYPE 0x0L
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904b0"
        BEGIN
            VALUE "CompanyName", "PreySense contributors"
            VALUE "FileDescription", "PreySense"
            VALUE "FileVersion", "{version_dot}"
            VALUE "InternalName", "PreySense.exe"
            VALUE "LegalCopyright", "GPL-3.0-or-later"
            VALUE "OriginalFilename", "PreySense.exe"
            VALUE "ProductName", "PreySense"
            VALUE "ProductVersion", "{product_version}"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x409, 1200
    END
END
"#,
        icon = rc_escape(&icon_path),
        manifest = rc_escape(&manifest_out),
        version_comma = version_comma,
        version_dot = version_dot,
    );

    let rc_path = out_dir.join("PreySense.rc");
    let res_path = out_dir.join("PreySense.res");
    fs::write(&rc_path, rc_content).expect("Failed to write PreySense.rc");

    let rc_exe = find_windows_sdk_rc().expect("Could not locate Windows SDK x64 rc.exe");
    let status = Command::new(&rc_exe)
        .args(["/nologo", "/fo"])
        .arg(&res_path)
        .arg(&rc_path)
        .status()
        .unwrap_or_else(|e| panic!("Failed to invoke {}: {e}", rc_exe.display()));
    assert!(
        status.success(),
        "rc.exe failed with exit code {status:?} compiling {}",
        rc_path.display()
    );

    println!("cargo:rustc-link-arg-bin=PreySense={}", res_path.display());
    println!("cargo:rerun-if-env-changed=PREYSENSE_EMIT_PDB");
    if env::var("PROFILE").as_deref() == Ok("release")
        && env::var_os("PREYSENSE_EMIT_PDB").is_none()
    {
        // Suppress standalone PreySense.pdb beside the single-file release executable.
        println!("cargo:rustc-link-arg-bin=PreySense=/DEBUG:NONE");
    }
}
