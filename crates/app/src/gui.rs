pub fn run() {
    gpui::Application::new()
        .with_assets(crate::assets::Assets)
        .run(crate::app::init);
}
