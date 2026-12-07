fn main() {
    check_version_sync();
    tauri_build::build()
}

/// 版本号的唯一真源是仓库根目录的 `package.json`：
/// `tauri.conf.json` 的 `version` 直接指向它（`../package.json`），前端用
/// `getVersion()` 读打包进来的值。Cargo 不支持从外部文件读版本，只能各写一份，
/// 所以这里做一致性校验——两边不一致时直接让构建失败，避免发出去的包版本对不上。
fn check_version_sync() {
    // package.json 变了要重新跑这个校验。
    println!("cargo:rerun-if-changed=../package.json");

    let pkg = std::fs::read_to_string("../package.json")
        .expect("读取 ../package.json 失败：版本号真源缺失");
    let wanted = read_version(&pkg).expect("package.json 里没有找到 version 字段");
    let current = env!("CARGO_PKG_VERSION");

    if wanted != current {
        panic!(
            "版本号不一致：package.json 是 {wanted}，Cargo.toml 是 {current}。\n\
             版本号唯一真源是 package.json，请把 src-tauri/Cargo.toml 的 version 改成 {wanted}。"
        );
    }
}

/// 只取顶层 `"version"` 之后第一个字符串字面量，避免引入 serde 依赖。
fn read_version(json: &str) -> Option<String> {
    let rest = json.split("\"version\"").nth(1)?;
    let start = rest.find('"')? + 1;
    let end = rest[start..].find('"')? + start;
    Some(rest[start..end].to_string())
}
