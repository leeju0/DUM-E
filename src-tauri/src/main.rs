#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod chat_history;
mod install;
mod memory;
mod model;
mod turn_summary;
mod user_profile;

use install::InstallState;
use model::ModelState;
use tauri::Manager;

fn main() {
    tauri::Builder::default()
        .manage(InstallState::default())
        .manage(ModelState::default())
        .manage(turn_summary::SummaryState::default())
        .setup(|app| {
            turn_summary::start(app.handle().clone());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            memory::memory_stats,
            chat_history::list_chats,
            chat_history::get_chat_messages,
            chat_history::save_chat_turn,
            chat_history::list_turn_summaries,
            chat_history::list_saved_memories,
            chat_history::list_saved_chats,
            chat_history::delete_turn_summary,
            user_profile::list_user_profile,
            user_profile::update_user_profile,
            user_profile::delete_user_profile,
            turn_summary::get_turn_summary_status,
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
                let summaries = app.state::<turn_summary::SummaryState>();
                let _foreground = summaries.prioritize();
                app.state::<ModelState>().shutdown();
            }
        });
}
