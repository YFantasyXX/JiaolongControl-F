use std::path::PathBuf;

/// 从仓库根 JiaoLongControl/VERSION 读取版本号，编译进 exe。
/// 纯 Rust 单一版本来源，避免打包脚本与运行时版本不一致（自动更新会比对版本号）。
fn app_version() -> String {
    let file = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../VERSION");
    if let Ok(text) = std::fs::read_to_string(&file) {
        let v = text.trim().trim_start_matches('v').trim_start_matches('V');
        if !v.is_empty() {
            return v.to_string();
        }
    }
    env!("CARGO_PKG_VERSION").to_string()
}

fn main() {
    println!("cargo:rerun-if-env-changed=JLC_TEST_NOADMIN");
    println!("cargo:rerun-if-changed=../../../VERSION");
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-changed=app-test.manifest");
    println!("cargo:rerun-if-changed=icons/icon.ico");
    // 本地生成的 gdiplus 导入库（OSD 浮层绘制）
    let libs = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("libs");
    println!("cargo:rustc-link-search=native={}", libs.display());

    let version = app_version();
    println!("cargo:rustc-env=JLC_VERSION={version}");

    // 正式版: requireAdministrator（EC/SMU/驱动服务需要管理员）；测试版: asInvoker
    let manifest = if std::env::var("JLC_TEST_NOADMIN").as_deref() == Ok("1") {
        "app-test.manifest"
    } else {
        "app.manifest"
    };
    let manifest_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(manifest)
        .display()
        .to_string()
        .replace('\\', "/");

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR missing"));
    let rc_path = out_dir.join("app.rc");
    let ico_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("icons/icon.ico")
        .display()
        .to_string()
        .replace('\\', "/");
    // 1 = 资源 ID，24 = RT_MANIFEST / 3 = RT_ICON
    std::fs::write(&rc_path, format!("1 24 \"{manifest_path}\"\n1 ICON \"{ico_path}\"\n"))
        .expect("write app.rc failed");
    embed_resource::compile(&rc_path, embed_resource::NONE)
        .manifest_required()
        .expect("embed manifest failed");
}
