//! Desktop launcher for the VectraSeco runtime.
//!
//! Release and `local` builds hide the console (`windows_subsystem`) so the
//! window is the only UI. The game process is spawned detached.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod background;
mod benchmarks;
mod cache;
mod commands;
mod config;
mod host;
mod nvprofile;
mod process;
mod runner;
mod saves;
mod controls;
mod profiles;
mod report;
mod session;
mod support;
mod updater;
mod user_env;

fn main() {
    let root = config::detect_root().unwrap_or_else(|_| {
        std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."))
    });
    updater::remove_leftovers(&root);
    tauri::Builder::default()
        .manage(commands::LauncherState {
            root,
            runtime_pid: std::sync::Mutex::new(None),
            prepare_pid: std::sync::Mutex::new(None),
            prepare_canceled: Default::default(),
            installing: Default::default(),
            report_draft: Default::default(),
            working: Default::default(),
        })
        .invoke_handler(tauri::generate_handler![
            commands::init_state,
            commands::save_config,
            commands::pick_game_dir,
            commands::launch_game,
            commands::game_status,
            commands::clear_cache,
            commands::open_paths,
            commands::open_log,
            commands::delete_backup,
            commands::restore_backup,
            commands::clean_old_versions,
            commands::clean_legacy_images,
            commands::open_external,
            commands::list_profiles,
            commands::save_profile,
            commands::apply_profile,
            commands::delete_profile,
            commands::reset_config,
            commands::read_controls,
            commands::save_controls,
            commands::last_session,
            commands::rename_benchmark,
            commands::delete_benchmark,
            commands::pick_background,
            commands::read_background,
            commands::clear_background,
            commands::read_user_env,
            commands::save_user_env,
            commands::open_link,
            commands::check_updates,
            commands::install_release,
            commands::read_update_source,
            commands::save_update_source,
            commands::get_benchmarks,
            commands::zip_logs,
            commands::draft_report,
            commands::make_report,
            commands::discard_report,
            commands::backup_saves,
            commands::install_dlss,
            commands::import_dlss,
            commands::apply_nv_profile,
            commands::check_nv_profile,
            commands::prepare_shaders,
            commands::stop_prepare_shaders,
            commands::support_info,
            commands::recommend
        ])
        .run(tauri::generate_context!())
        .expect("não foi possível abrir a janela do launcher");
}
