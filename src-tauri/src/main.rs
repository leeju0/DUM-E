#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod chat_history;
mod install;
mod memory;
mod model;

use install::InstallState;
use model::ModelState;
use tauri::Manager;

fn main() {
    tauri::Builder::default()
        .manage(InstallState::default())
        .manage(ModelState::default())
        .invoke_handler(tauri::generate_handler![
            memory::memory_stats,
            chat_history::list_chats,
            chat_history::get_chat_messages,
            chat_history::save_chat_turn,
            chat_history::rename_chat,
            chat_history::delete_chat,
            model::model_status,
            model::load_model,
            model::unload_model,
            model::send_message,
            install::install_model,
            install::cancel_model_install,
            install::default_model_installed,
            install::open_model_page,
            install::remove_default_model,
        ])
        .build(tauri::generate_context!())
        .expect("Failed to initialize DUM-E")
        .run(|app, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                app.state::<ModelState>().shutdown();
            }
        });
}
