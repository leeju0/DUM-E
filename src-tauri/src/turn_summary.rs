use crate::{chat_history, model::{self, ModelState}};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, sync::Mutex, time::Duration};
use tauri::{async_runtime, AppHandle, Emitter, Manager};
use tempfile::{NamedTempFile, TempPath};
use tokio::sync::Notify;

const SUMMARY_TEMPFILE_UNAVAILABLE: &str = "SUMMARY_TEMPFILE_UNAVAILABLE";

#[derive(Deserialize, Serialize)]
pub(crate) struct TurnSummary {
    pub user: String,
    pub assistant: String,
}

#[derive(Default)]
pub struct SummaryState {
    priority: Mutex<Priority>,
    wake: Notify,
}

#[derive(Default)]
struct Priority {
    foreground: usize,
    cancel_file: Option<TempPath>,
}

pub(crate) struct Foreground<'a>(&'a SummaryState);

struct SummaryRun<'a> {
    state: &'a SummaryState,
    path: PathBuf,
}

impl SummaryState {
    pub(crate) fn schedule(&self) {
        self.wake.notify_one();
    }

    pub(crate) fn prioritize(&self) -> Foreground<'_> {
        let mut priority = self.priority.lock().unwrap();
        priority.foreground += 1;
        // The loaded worker checks the file during prefill and between tokens.
        drop(priority.cancel_file.take());
        Foreground(self)
    }

    fn begin(&self) -> std::io::Result<Option<SummaryRun<'_>>> {
        let mut priority = self.priority.lock().unwrap();
        if priority.foreground != 0 || priority.cancel_file.is_some() {
            return Ok(None);
        }
        let file = NamedTempFile::new()?.into_temp_path();
        let path = file.to_path_buf();
        priority.cancel_file = Some(file);
        Ok(Some(SummaryRun { state: self, path }))
    }

    fn is_active(&self) -> bool {
        self.priority.lock().unwrap().cancel_file.is_some()
    }
}

impl Drop for Foreground<'_> {
    fn drop(&mut self) {
        let mut priority = self.0.priority.lock().unwrap();
        priority.foreground -= 1;
        if priority.foreground == 0 {
            self.0.schedule();
        }
    }
}

impl Drop for SummaryRun<'_> {
    fn drop(&mut self) {
        drop(self.state.priority.lock().unwrap().cancel_file.take());
    }
}

#[tauri::command]
pub fn get_turn_summary_status(state: tauri::State<'_, SummaryState>) -> bool {
    state.is_active()
}

pub(crate) fn start(app: AppHandle) {
    async_runtime::spawn(async move {
        let state = app.state::<SummaryState>();
        loop {
            state.wake.notified().await;
            if let Err(error) = process_pending(&app, &state).await {
                eprintln!("Turn summary queue paused: {error}");
                if matches!(error.as_str(), chat_history::CHAT_HISTORY_UNAVAILABLE | SUMMARY_TEMPFILE_UNAVAILABLE) {
                    tokio::time::sleep(Duration::from_secs(3)).await;
                    state.schedule();
                }
            }
        }
    });
}

async fn process_pending(app: &AppHandle, state: &SummaryState) -> Result<(), String> {
    while app.state::<ModelState>().process_ids()[0] != 0 {
        let Some(turn) = chat_history::with_history(app.clone(), chat_history::next_pending_turn).await? else {
            break;
        };
        let Some(run) = state.begin().map_err(|error| {
            eprintln!("Could not create the summary cancellation file: {error}");
            SUMMARY_TEMPFILE_UNAVAILABLE.to_owned()
        })? else {
            break;
        };
        let _ = app.emit("turn-summary-status", true);
        let result = model::summarize_turn(
            app.clone(), turn.user_input, turn.assistant_output, turn.has_original, run.path.clone(),
        ).await;
        let cancelled = !run.path.is_file();
        drop(run);
        let _ = app.emit("turn-summary-status", false);

        let summary = match result {
            Err(ref error) if matches!(error.as_str(), "SUMMARY_CANCELLED" | "MODEL_NOT_LOADED") => break,
            _ if cancelled => break,
            Err(ref error) if matches!(error.as_str(), "SUMMARY_UNAVAILABLE" | "GENERATION_FAILED") => None,
            result => Some(result?),
        };
        if chat_history::with_history(app.clone(), move |connection| {
            chat_history::save_turn_summary(connection, turn.id, summary.as_ref())
        }).await? {
            chat_history::notify_summaries_changed(app, &turn.chat_id);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn foreground_cancels_summary_and_defers_it_until_idle() {
        let state = SummaryState::default();
        let run = state.begin().unwrap().unwrap();
        assert!(run.path.is_file());
        let first = state.prioritize();
        let second = state.prioritize();
        assert!(!run.path.exists());
        assert!(state.begin().unwrap().is_none());
        drop(run);
        drop(first);
        assert!(state.begin().unwrap().is_none());
        drop(second);
        assert!(state.begin().unwrap().unwrap().path.is_file());
    }
}
