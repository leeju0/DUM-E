use crate::{chat_history, model::{self, ModelState}, user_profile};
use serde::{Deserialize, Serialize};
use std::{future::Future, path::PathBuf, sync::Mutex, time::Duration};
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

    fn has_foreground(&self) -> bool {
        self.priority.lock().unwrap().foreground != 0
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
    let mut index_available = true;
    while !state.has_foreground() {
        let indexed = if index_available {
            match index_next_memory(app, state).await {
                Ok(indexed) => indexed,
                Err(error) if matches!(error.as_str(), chat_history::CHAT_HISTORY_UNAVAILABLE | SUMMARY_TEMPFILE_UNAVAILABLE) => return Err(error),
                Err(error) => {
                    eprintln!("Memory indexing paused: {error}");
                    index_available = false;
                    false
                }
            }
        } else {
            false
        };
        let summarized = summarize_next_turn(app, state).await?;
        let profiled = extract_next_profile(app, state).await?;
        let synthesized = synthesize_next_profile(app, state).await?;
        if !indexed && !summarized && !profiled && !synthesized {
            break;
        }
    }
    Ok(())
}

async fn extract_next_profile(app: &AppHandle, state: &SummaryState) -> Result<bool, String> {
    if app.state::<ModelState>().process_ids()[0] == 0 || state.has_foreground() {
        return Ok(false);
    }
    let Some(turn) = chat_history::with_history(app.clone(), |connection| {
        user_profile::next_pending_turn(connection)
    }).await? else {
        return Ok(false);
    };
    let existing = chat_history::with_history(app.clone(), |connection| {
        user_profile::list(connection)
    }).await?;
    let operations = match run_when_idle(app, state, |cancel_path| {
        model::extract_user_profile(app.clone(), turn.user_input.clone(), existing, cancel_path)
    }).await {
        Ok(Some(operations)) => operations,
        Ok(None) => return Ok(false),
        Err(error) if error == "MODEL_NOT_LOADED" => return Ok(false),
        Err(error) if matches!(error.as_str(), "PROFILE_EXTRACTION_UNAVAILABLE" | "GENERATION_FAILED") => {
            eprintln!("User profile extraction skipped: {error}");
            chat_history::with_history(app.clone(), move |connection| {
                user_profile::mark_failed(connection, turn.id)
            }).await?;
            return Ok(true);
        }
        Err(error) => return Err(error),
    };
    let changed = chat_history::with_history(app.clone(), move |connection| {
        user_profile::apply_operations(connection, &turn, &operations)
    }).await?;
    if changed {
        user_profile::notify_changed(app);
    }
    Ok(true)
}

async fn synthesize_next_profile(app: &AppHandle, state: &SummaryState) -> Result<bool, String> {
    if app.state::<ModelState>().process_ids()[0] == 0 || state.has_foreground() {
        return Ok(false);
    }
    let Some(pending) = chat_history::with_history(app.clone(), |connection| {
        user_profile::next_synthesis(connection)
    }).await? else {
        return Ok(false);
    };
    let synthesis = match run_when_idle(app, state, |cancel_path| {
        model::synthesize_user_profile(app.clone(), &pending, cancel_path)
    }).await {
        Ok(Some(synthesis)) => synthesis,
        Ok(None) => return Ok(false),
        Err(error) if error == "MODEL_NOT_LOADED" => return Ok(false),
        Err(error) if matches!(error.as_str(), "PROFILE_SYNTHESIS_UNAVAILABLE" | "GENERATION_FAILED") => {
            eprintln!("User profile synthesis deferred: {error}");
            return Ok(false);
        }
        Err(error) => return Err(error),
    };
    let changed = chat_history::with_history(app.clone(), move |connection| {
        user_profile::save_synthesis(connection, &pending, &synthesis.gist, &synthesis.text)
    }).await?;
    if changed {
        user_profile::notify_changed(app);
    }
    Ok(changed)
}

async fn summarize_next_turn(app: &AppHandle, state: &SummaryState) -> Result<bool, String> {
    if app.state::<ModelState>().process_ids()[0] == 0 || state.has_foreground() {
        return Ok(false);
    }
    let Some(turn) = chat_history::with_history(app.clone(), chat_history::next_pending_turn).await? else {
        return Ok(false);
    };
    let summary = match run_when_idle(app, state, |cancel_path| {
        model::summarize_turn(app.clone(), turn.user_input, turn.assistant_output, turn.has_original, cancel_path)
    }).await {
        Ok(Some(summary)) => Some(summary),
        Ok(None) => return Ok(false),
        Err(error) if error == "MODEL_NOT_LOADED" => return Ok(false),
        Err(error) if matches!(error.as_str(), "SUMMARY_UNAVAILABLE" | "GENERATION_FAILED") => None,
        Err(error) => return Err(error),
    };
    if chat_history::with_history(app.clone(), move |connection| {
        chat_history::save_turn_summary(connection, turn.id, summary.as_ref())
    }).await? {
        chat_history::notify_summaries_changed(app, &turn.chat_id);
    }
    Ok(true)
}

async fn index_next_memory(app: &AppHandle, state: &SummaryState) -> Result<bool, String> {
    let Some(key) = model::hd_index_key(app.clone()).await? else { return Ok(false); };
    let pending_key = key.clone();
    let Some(memory) = chat_history::with_history(app.clone(), move |connection| {
        chat_history::next_memory_to_index(connection, &pending_key)
    }).await? else { return Ok(false); };

    let text = format!("User: {}\nAssistant: {}", memory.summary.user, memory.summary.assistant);
    let Some(codes) = run_when_idle(app, state, |cancel_path| {
        model::encode_hd(app.clone(), key.clone(), text, false, Some(cancel_path))
    }).await? else { return Ok(false); };
    chat_history::with_history(app.clone(), move |connection| {
        chat_history::save_memory_vector(connection, &memory, &key, &codes)
    }).await?;
    Ok(true)
}

async fn run_when_idle<T, F>(
    app: &AppHandle, state: &SummaryState, work: impl FnOnce(PathBuf) -> F,
) -> Result<Option<T>, String>
where
    F: Future<Output = Result<T, String>>,
{
    let Some(run) = state.begin().map_err(|error| {
        eprintln!("Could not create the memory cancellation file: {error}");
        SUMMARY_TEMPFILE_UNAVAILABLE.to_owned()
    })? else { return Ok(None); };
    let _ = app.emit("turn-summary-status", true);
    let result = work(run.path.clone()).await;
    let cancelled = !run.path.is_file();
    drop(run);
    let _ = app.emit("turn-summary-status", false);
    if cancelled || matches!(&result, Err(error) if error == "SUMMARY_CANCELLED") {
        Ok(None)
    } else {
        result.map(Some)
    }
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
