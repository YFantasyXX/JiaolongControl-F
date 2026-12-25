use std::path::PathBuf;

/// 从 JiaoLongControl.csproj 的 <AppVersion> 读取版本号, 编译进 exe。
///
/// 单一版本来源: csproj 的 AppVersion。Rust 侧不再单独维护常量,
/// 避免打包脚本与运行时版本不一致 (更新检查会比对版本号)。
///
/// 找不到 csproj 时回退到 Cargo.toml 的 CARGO_PKG_VERSION。
fn app_version() -> String {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../JiaoLongControl.csproj");
    if let Ok(text) = std::fs::read_to_string(&manifest) {
        if let Some(v) = text
            .lines()
            .find_map(|l| {
                let l = l.trim();
                l.strip_prefix("<AppVersion>")
                    .and_then(|l| l.strip_suffix("</AppVersion>"))
                    .map(|s| s.trim().to_string())
            })
            .filter(|s| !s.is_empty())
        {
            return v;
        }
    }
    env!("CARGO_PKG_VERSION").to_string()
}

fn main() {
    println!("cargo:rerun-if-env-changed=JLC_TEST_NOADMIN");
    // 版本号来源在 csproj, 改动它要重编
    println!("cargo:rerun-if-changed=../../../JiaoLongControl.csproj");

    let version = app_version();
    println!("cargo:rustc-env=JLC_VERSION={version}");

    let manifest = if std::env::var("JLC_TEST_NOADMIN").as_deref() == Ok("1") {
        include_str!("app-test.manifest")
    } else {
        include_str!("app.manifest")
    };
    let windows = tauri_build::WindowsAttributes::new().app_manifest(manifest);
    let attrs = tauri_build::Attributes::new().windows_attributes(windows);
    tauri_build::try_build(attrs).expect("failed to run tauri-build");
}
