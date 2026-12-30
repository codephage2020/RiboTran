pub fn run() {
    // Start only with the saved processing policy. A missing profile is
    // handled by Store::load, while an unreadable one needs user action.
    let store = ribotran_core::Store::new();
    let settings = match store.load() {
        Ok(settings) => settings,
        Err(error) => {
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Error)
                .set_title("RiboTran 无法读取设置")
                .set_description(format!(
                    "{error}\n\n原配置已保留。请修复文件或从备份恢复后，重新打开 RiboTran。"
                ))
                .show();
            return;
        }
    };
    gpui::Application::new()
        .with_assets(crate::assets::Assets)
        .run(move |cx| crate::app::init(store, settings, cx));
}
