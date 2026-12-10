// コピー元: /home/chiba/git/rmemo/crates/rmemo/build.rs (コミット 161e005241cbf22e742b22aa837f6badd936e476700eb8b8b45ae914ec2fcf07)
fn main() {
    // 画面なしのテスト (`i-slint-backend-testing` の `ElementHandle`) が要素を探すには、デバッグ情報が要る。
    // リリースの実行ファイルには入れない。
    let release = std::env::var("PROFILE").as_deref() == Ok("release");
    let config = slint_build::CompilerConfiguration::new().with_debug_info(!release);
    slint_build::compile_with_config("ui/app.slint", config).unwrap();
}
