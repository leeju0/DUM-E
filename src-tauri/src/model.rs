use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    env,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc, Mutex,
    },
};
use tauri::{async_runtime, AppHandle, Manager};

const CHAT_WORKER: &str = include_str!("../../backend/chat_worker.py");
const WORKER_UNAVAILABLE: &str = "WORKER_UNAVAILABLE";

pub(crate) fn final_reply(reply: &str) -> &str {
    let mut reply = reply.trim_start();
    while let Some(thinking) = reply.strip_prefix("<think>") {
        let Some((_, answer)) = thinking.split_once("</think>") else {
            return "";
        };
        reply = answer.trim_start();
    }
    reply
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
        Ok(Self { child, pid, stdin, stdout: BufReader::new(stdout), path: String::new() })
    }

    fn request(&mut self, payload: Value) -> Result<String, String> {
        writeln!(self.stdin, "{payload}").map_err(|_| WORKER_UNAVAILABLE.to_owned())?;
        let mut line = String::new();
        self.stdout.read_line(&mut line).map_err(|_| WORKER_UNAVAILABLE.to_owned())?;
        let response: Value = serde_json::from_str(&line).map_err(|_| WORKER_UNAVAILABLE.to_owned())?;
        if let Some(error) = response["error"].as_str() {
            return Err(error.to_owned());
        }
        response["result"].as_str().map(str::to_owned).ok_or_else(|| WORKER_UNAVAILABLE.to_owned())
    }

    fn is_running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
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
    with_worker(app, kind, move |slot, pid| {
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
        let loaded_path = worker.path.clone();
        *slot = Some(worker);
        Ok(loaded_path)
    })
    .await
}

#[tauri::command]
pub async fn unload_model(app: AppHandle, kind: ModelKind) -> Result<(), String> {
    with_worker(app, kind, |slot, _| {
        slot.take();
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn send_message(
    app: AppHandle,
    messages: Vec<Value>,
    assistant_name: String,
) -> Result<String, String> {
    with_worker(app, ModelKind::Chat, move |slot, _| {
        let worker = slot.as_mut().ok_or_else(|| "MODEL_NOT_LOADED".to_owned())?;
        let response = worker.request(json!({
            "command": "chat",
            "messages": messages,
            "assistantName": assistant_name,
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

#[cfg(test)]
mod tests {
    use super::final_reply;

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
}
