use crate::chat_history;
use crate::turn_summary::{SummaryState, TurnSummary};
use crate::user_profile::{
    PendingSynthesis, ProfileOperation, ProfileOperations, ProfileSynthesis, UserProfileItem,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    env,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc, Mutex,
    },
};
use tauri::{async_runtime, ipc::Channel, AppHandle, Manager};

const CHAT_WORKER: &str = include_str!("../../backend/chat_worker.py");
const WORKER_UNAVAILABLE: &str = "WORKER_UNAVAILABLE";
const THOUGHT_MARKERS: [(&str, &str); 2] = [
    ("<think>", "</think>"),
    ("<|channel>thought", "<channel|>"),
];

pub(crate) fn final_reply(reply: &str) -> &str {
    visible_reply_start(reply).unwrap_or_default()
}

fn visible_reply_start(reply: &str) -> Option<&str> {
    let mut reply = reply.trim_start();
    while let Some((open, close)) = THOUGHT_MARKERS.iter().copied().find(|(open, _)| reply.starts_with(*open)) {
        reply = reply[open.len()..].split_once(close)?.1.trim_start();
    }
    if THOUGHT_MARKERS.iter().any(|(open, _)| open.starts_with(reply)) {
        return None;
    }
    Some(reply)
}

fn visible_reply_deltas(mut emit: impl FnMut(&str)) -> impl FnMut(&str) {
    let mut prefix = String::new();
    let mut started = false;
    move |delta| {
        if started {
            emit(delta);
            return;
        }
        prefix.push_str(delta);
        if let Some(visible) = visible_reply_start(&prefix) {
            emit(visible);
            prefix.clear();
            started = true;
        }
    }
}

#[derive(Default)]
pub struct ModelState {
    chat: ModelSlot,
    embedding: ModelSlot,
}

#[derive(Default)]
struct ModelSlot {
    worker: Mutex<Option<Worker>>,
    pid: Arc<AtomicU32>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelKind {
    Chat,
    Embedding,
}

impl ModelKind {
    fn mode(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Embedding => "embedding",
        }
    }
}

impl ModelState {
    fn slot(&self, kind: ModelKind) -> &ModelSlot {
        match kind {
            ModelKind::Chat => &self.chat,
            ModelKind::Embedding => &self.embedding,
        }
    }

    pub fn process_ids(&self) -> [u32; 2] {
        [self.chat.pid.load(Ordering::Relaxed), self.embedding.pid.load(Ordering::Relaxed)]
    }

    pub fn shutdown(&self) {
        for kind in [ModelKind::Chat, ModelKind::Embedding] {
            if let Ok(mut slot) = self.slot(kind).worker.lock() {
                slot.take();
            }
        }
    }

    pub fn remove_under(
        &self,
        kind: ModelKind,
        directory: &Path,
        remove: impl FnOnce() -> Result<(), String>,
    ) -> Result<Option<String>, String> {
        let mut slot = self.slot(kind).worker.lock().map_err(|_| WORKER_UNAVAILABLE.to_owned())?;
        let resolved = directory.canonicalize().map_err(|_| "MODEL_REMOVE_FAILED")?;
        if slot.as_ref().is_some_and(|worker| Path::new(&worker.path).starts_with(&resolved)) {
            slot.take();
        }
        remove()?;
        Ok(slot.as_ref().map(|worker| worker.path.clone()))
    }
}

struct Worker {
    child: Child,
    pid: Arc<AtomicU32>,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    path: String,
    hd_index_key: Option<String>,
}

impl Worker {
    fn spawn(kind: ModelKind, pid: Arc<AtomicU32>) -> Result<Self, String> {
        let python = env::var_os("DUME_PYTHON").unwrap_or_else(|| "python3".into());
        let mut child = Command::new(python)
            .args(["-u", "-c", CHAT_WORKER, kind.mode()])
            .env("PYTHONIOENCODING", "utf-8")
            .env("HF_HUB_OFFLINE", "1")
            .env("TRANSFORMERS_OFFLINE", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|error| {
                eprintln!("Failed to start Python: {error}");
                "PYTHON_UNAVAILABLE".to_owned()
            })?;

        let stdin = child.stdin.take().expect("Python stdin was configured as a pipe");
        let stdout = child.stdout.take().expect("Python stdout was configured as a pipe");
        pid.store(child.id(), Ordering::Relaxed);
        Ok(Self { child, pid, stdin, stdout: BufReader::new(stdout), path: String::new(), hd_index_key: None })
    }

    fn request(&mut self, payload: Value) -> Result<String, String> {
        self.request_with_deltas(payload, |_| {})
    }

    fn request_with_deltas(&mut self, payload: Value, on_delta: impl FnMut(&str)) -> Result<String, String> {
        writeln!(self.stdin, "{payload}").map_err(|_| WORKER_UNAVAILABLE.to_owned())?;
        read_worker_response(&mut self.stdout, on_delta)
    }

    fn is_running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

fn read_worker_response(reader: &mut impl BufRead, mut on_delta: impl FnMut(&str)) -> Result<String, String> {
    let mut line = String::new();
    loop {
        reader.read_line(&mut line).map_err(|_| WORKER_UNAVAILABLE.to_owned())?;
        let response: Value = serde_json::from_str(&line).map_err(|_| WORKER_UNAVAILABLE.to_owned())?;
        if let Some(delta) = response["delta"].as_str() {
            on_delta(delta);
            line.clear();
            continue;
        }
        if let Some(error) = response["error"].as_str() {
            return Err(error.to_owned());
        }
        return response["result"].as_str().map(str::to_owned).ok_or_else(|| WORKER_UNAVAILABLE.to_owned());
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.pid.store(0, Ordering::Relaxed);
    }
}

async fn with_worker<T, F>(app: AppHandle, kind: ModelKind, action: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&mut Option<Worker>, &Arc<AtomicU32>) -> Result<T, String> + Send + 'static,
{
    async_runtime::spawn_blocking(move || {
        let state = app.state::<ModelState>();
        let model = state.slot(kind);
        let mut slot = model.worker.lock().map_err(|_| WORKER_UNAVAILABLE.to_owned())?;
        if slot.as_mut().is_some_and(|worker| !worker.is_running()) {
            slot.take();
        }
        action(&mut slot, &model.pid)
    })
    .await
    .map_err(|_| WORKER_UNAVAILABLE.to_owned())?
}

#[tauri::command]
pub async fn model_status(app: AppHandle, kind: ModelKind) -> Result<Option<String>, String> {
    with_worker(app, kind, |slot, _| Ok(slot.as_ref().map(|worker| worker.path.clone()))).await
}

#[tauri::command]
pub async fn load_model(app: AppHandle, kind: ModelKind, path: String) -> Result<String, String> {
    let summaries = app.state::<SummaryState>();
    let _foreground = matches!(kind, ModelKind::Chat).then(|| summaries.prioritize());
    let loaded_path = with_worker(app.clone(), kind, move |slot, pid| {
        if path.trim().is_empty() {
            return Err(match kind {
                ModelKind::Chat => "INVALID_MODEL_PATH",
                ModelKind::Embedding => "INVALID_EMBEDDING_PATH",
            }.to_owned());
        }
        // Release the current model before loading another to cap memory usage.
        slot.take();
        let mut worker = Worker::spawn(kind, Arc::clone(pid))?;
        worker.path = worker.request(json!({ "command": "load", "path": path }))?;
        if matches!(kind, ModelKind::Embedding) {
            let key = worker.request(json!({ "command": "hd_index_key" }))?;
            worker.hd_index_key = (!key.is_empty()).then_some(key);
        }
        let loaded_path = worker.path.clone();
        *slot = Some(worker);
        Ok(loaded_path)
    })
    .await?;
    if matches!(kind, ModelKind::Chat) {
        let _ = chat_history::with_history(app.clone(), chat_history::requeue_failed_summaries).await;
        let _ = chat_history::with_history(app.clone(), |connection| {
            crate::user_profile::requeue_failed(connection)
        }).await;
    }
    summaries.schedule();
    Ok(loaded_path)
}

#[tauri::command]
pub async fn unload_model(app: AppHandle, kind: ModelKind) -> Result<(), String> {
    let summaries = app.state::<SummaryState>();
    let _foreground = matches!(kind, ModelKind::Chat).then(|| summaries.prioritize());
    with_worker(app.clone(), kind, |slot, _| {
        slot.take();
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn send_message(
    app: AppHandle,
    chat_id: Option<String>,
    user_input: String,
    assistant_name: String,
    chunks: Channel<String>,
) -> Result<String, String> {
    let summaries = app.state::<SummaryState>();
    let _foreground = summaries.prioritize();
    let (mut context, profile) = chat_history::with_history(app.clone(), move |connection| {
        let mut context = chat_history::recent_context(connection, chat_id.as_deref())?;
        context.current_time = chat_history::current_time(connection)?;
        let profile = crate::user_profile::list(connection)?;
        Ok((context, profile))
    })
    .await?;
    let memories = match recall_memories(&app, &user_input, context.turn_ids).await {
        Ok(memories) => memories,
        Err(error) => {
            eprintln!("Memory retrieval unavailable: {error}");
            Vec::new()
        }
    };
    context.messages.push(chat_history::ChatMessage {
        role: "user",
        content: user_input,
        occurred_at: Some(context.current_time.clone()),
    });
    with_worker(app.clone(), ModelKind::Chat, move |slot, _| {
        let worker = slot.as_mut().ok_or_else(|| "MODEL_NOT_LOADED".to_owned())?;
        let response = worker.request_with_deltas(json!({
            "command": "chat",
            "messages": context.messages,
            "memories": memories,
            "assistantName": assistant_name,
            "currentTime": context.current_time,
            "profile": profile,
        }), visible_reply_deltas(|delta| {
            let _ = chunks.send(delta.to_owned());
        }));
        if matches!(&response, Err(error) if error == WORKER_UNAVAILABLE) {
            slot.take();
        }
        response.and_then(|raw| {
            let reply = final_reply(&raw);
            if reply.is_empty() {
                return Err("GENERATION_FAILED".to_owned());
            }
            Ok(reply.to_owned())
        })
    })
    .await
}

async fn recall_memories(
    app: &AppHandle, query: &str, exclude_ids: Vec<i64>,
) -> Result<Vec<chat_history::RetrievedMemory>, String> {
    let Some(key) = hd_index_key(app.clone()).await? else {
        return Ok(Vec::new());
    };
    let codes = encode_hd(app.clone(), key.clone(), query.to_owned(), true, None).await?;
    chat_history::with_history(app.clone(), move |connection| {
        chat_history::relevant_memories(connection, &key, &codes, &exclude_ids)
    }).await
}

pub(crate) async fn hd_index_key(app: AppHandle) -> Result<Option<String>, String> {
    with_worker(app, ModelKind::Embedding, |slot, _| {
        Ok(slot.as_ref().and_then(|worker| worker.hd_index_key.clone()))
    }).await
}

pub(crate) async fn encode_hd(
    app: AppHandle, key: String, text: String, is_query: bool, cancel_path: Option<PathBuf>,
) -> Result<Vec<u8>, String> {
    with_worker(app, ModelKind::Embedding, move |slot, _| {
        if cancel_path.as_ref().is_some_and(|path| !path.is_file()) {
            return Err("SUMMARY_CANCELLED".to_owned());
        }
        let worker = slot.as_mut().filter(|worker| worker.hd_index_key.as_deref() == Some(key.as_str()))
            .ok_or_else(|| "HD_ENCODER_UNAVAILABLE".to_owned())?;
        let response = worker.request(json!({
            "command": "embed_hd",
            "text": text,
            "isQuery": is_query,
            "cancelPath": cancel_path,
        }));
        if matches!(&response, Err(error) if error == WORKER_UNAVAILABLE) {
            slot.take();
        }
        let hex = response?;
        if hex.is_empty() || hex.len() % (chat_history::HD_CHUNK_BYTES * 2) != 0 {
            return Err("HD_EMBEDDING_FAILED".to_owned());
        }
        hex.as_bytes().chunks_exact(2).map(|pair| {
            std::str::from_utf8(pair).ok().and_then(|pair| u8::from_str_radix(pair, 16).ok())
                .ok_or_else(|| "HD_EMBEDDING_FAILED".to_owned())
        }).collect()
    }).await
}

pub(crate) async fn summarize_turn(
    app: AppHandle,
    user_input: String,
    assistant_output: String,
    allow_quotes: bool,
    cancel_path: PathBuf,
) -> Result<TurnSummary, String> {
    with_worker(app, ModelKind::Chat, move |slot, _| {
        if !cancel_path.is_file() {
            return Err("SUMMARY_CANCELLED".to_owned());
        }
        let worker = slot.as_mut().ok_or_else(|| "MODEL_NOT_LOADED".to_owned())?;
        let response = worker.request(json!({
            "command": "summarize",
            "userInput": user_input,
            "assistantOutput": assistant_output,
            "allowQuotes": allow_quotes,
            "cancelPath": cancel_path,
        }));
        if matches!(&response, Err(error) if error == WORKER_UNAVAILABLE) {
            slot.take();
        }
        serde_json::from_str(&response?).map_err(|_| "SUMMARY_UNAVAILABLE".to_owned())
    }).await
}

pub(crate) async fn extract_user_profile(
    app: AppHandle,
    user_input: String,
    existing_items: Vec<UserProfileItem>,
    cancel_path: PathBuf,
) -> Result<Vec<ProfileOperation>, String> {
    with_worker(app, ModelKind::Chat, move |slot, _| {
        if !cancel_path.is_file() {
            return Err("SUMMARY_CANCELLED".to_owned());
        }
        let worker = slot.as_mut().ok_or_else(|| "MODEL_NOT_LOADED".to_owned())?;
        let response = worker.request(json!({
            "command": "extract_profile",
            "userInput": user_input,
            "existingItems": existing_items,
            "cancelPath": cancel_path,
        }));
        if matches!(&response, Err(error) if error == WORKER_UNAVAILABLE) {
            slot.take();
        }
        let parsed: ProfileOperations = serde_json::from_str(&response?)
            .map_err(|_| "PROFILE_EXTRACTION_UNAVAILABLE".to_owned())?;
        Ok(parsed.items)
    })
    .await
}

pub(crate) async fn synthesize_user_profile(
    app: AppHandle,
    pending: &PendingSynthesis,
    cancel_path: PathBuf,
) -> Result<ProfileSynthesis, String> {
    let category = pending.category.clone();
    let tag = pending.tag.clone();
    let observations = pending.observations.clone();
    with_worker(app, ModelKind::Chat, move |slot, _| {
        if !cancel_path.is_file() {
            return Err("SUMMARY_CANCELLED".to_owned());
        }
        let worker = slot.as_mut().ok_or_else(|| "MODEL_NOT_LOADED".to_owned())?;
        let response = worker.request(json!({
            "command": "synthesize_profile",
            "category": category,
            "tag": tag,
            "observations": observations,
            "cancelPath": cancel_path,
        }));
        if matches!(&response, Err(error) if error == WORKER_UNAVAILABLE) {
            slot.take();
        }
        serde_json::from_str(&response?).map_err(|_| "PROFILE_SYNTHESIS_UNAVAILABLE".to_owned())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::{final_reply, read_worker_response, visible_reply_deltas};

    #[test]
    fn hides_reasoning_without_a_final_answer() {
        assert_eq!(final_reply("<think>Unfinished reasoning"), "");
        assert_eq!(final_reply("<think>Reasoning only</think>\n"), "");
    }

    #[test]
    fn preserves_think_tags_in_the_answer_body() {
        let answer = "예시입니다.\n\n`<think>내용</think>`";
        assert_eq!(final_reply(answer), answer);
    }

    #[test]
    fn streams_only_visible_text_when_thought_tags_are_split() {
        let mut displayed = Vec::new();
        {
            let mut forward = visible_reply_deltas(|text| displayed.push(text.to_owned()));
            for chunk in [" \n<th", "ink>draft</thi", "nk>\n<|ch", "annel>thought\nmore<channel|>", "\n안녕", "하세요"] {
                forward(chunk);
            }
        }
        assert_eq!(displayed, ["안녕", "하세요"]);
        assert_eq!(final_reply("<|channel>thought\nprivate"), "");
    }

    #[test]
    fn reads_chunks_then_the_final_reply_without_consuming_the_next_request() {
        let stream = concat!(
            "{\"delta\":\"한\"}\n",
            "{\"delta\":\"글\"}\n",
            "{\"result\":\"한글\"}\n",
            "{\"result\":\"next\"}\n",
        );
        let mut protocol = std::io::Cursor::new(stream.as_bytes());
        let mut deltas = Vec::new();
        assert_eq!(read_worker_response(&mut protocol, |text| deltas.push(text.to_owned())).unwrap(), "한글");
        assert_eq!(deltas, ["한", "글"]);
        assert_eq!(read_worker_response(&mut protocol, |_| {}).unwrap(), "next");
    }
}
