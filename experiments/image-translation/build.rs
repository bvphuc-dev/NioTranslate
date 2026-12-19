fn main() {
    let settings_chrome = tauri_build::InlinedPlugin::new().commands(&["window_action"]);
    tauri_build::try_build(
        tauri_build::Attributes::new().plugin("settings-chrome", settings_chrome),
    )
    .expect("build scoped local Settings permissions");
}
