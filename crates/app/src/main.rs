mod agent;
mod api;
mod app;
mod assets;
mod cli;
mod components;
mod document_view;
mod glass;
mod glossary;
mod gui;
mod layer;
mod local_ai;
mod login_item;
mod mcp;
mod motion;
mod native_window;
mod panel;
mod picker;
mod pine;
mod platform;
mod server;
mod services;
mod settings;
mod state;
mod text_area;
mod theme;
mod writing;

fn main() {
    use clap::CommandFactory;
    let cli_mode = std::env::args_os().nth(1).is_some_and(|arg| {
        arg.to_str().is_some_and(|name| {
            matches!(
                name,
                "--json" | "--help" | "-h" | "--version" | "-V" | "help"
            ) || cli::Cli::command().find_subcommand(name).is_some()
        })
    });
    if cli_mode {
        cli::main_entry();
    } else {
        gui::run();
    }
}
