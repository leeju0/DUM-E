use crate::model::{ModelKind, ModelState};
use crate::turn_summary::SummaryState;
use reqwest::Client;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};
use tauri::{async_runtime, ipc::Channel, AppHandle, Manager};
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;

#[derive(Default)]
pub struct InstallState(Mutex<Option<CancellationToken>>);

struct ActiveInstall<'a> {
    state: &'a InstallState,
    token: CancellationToken,
}

impl InstallState {
    fn begin(&self) -> Result<ActiveInstall<'_>, &'static str> {
        let mut active = self.0.lock().map_err(|_| "MODEL_DOWNLOAD_FAILED")?;
        if active.is_some() {
            return Err("MODEL_INSTALL_IN_PROGRESS");
        }
        let token = CancellationToken::new();
        *active = Some(token.clone());
        Ok(ActiveInstall { state: self, token })
    }

    fn cancel(&self) -> Result<(), &'static str> {
        let active = self.0.lock().map_err(|_| "MODEL_DOWNLOAD_FAILED")?;
        if let Some(token) = active.as_ref() {
            token.cancel();
        }
        Ok(())
    }
}

impl Drop for ActiveInstall<'_> {
    fn drop(&mut self) {
        if let Ok(mut active) = self.state.0.lock() {
            *active = None;
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadProgress {
    percent: u8,
    remaining_seconds: Option<u64>,
}

struct Model {
    repository: &'static str,
    revision: &'static str,
    folder: &'static str,
    files: &'static [ModelFile],
}

struct ModelFile {
    path: &'static str,
    bytes: u64,
    sha256: Option<&'static str>,
}

impl ModelFile {
    const fn new(path: &'static str, bytes: u64) -> Self {
        Self { path, bytes, sha256: None }
    }

    const fn verified(path: &'static str, bytes: u64, sha256: &'static str) -> Self {
        Self { path, bytes, sha256: Some(sha256) }
    }
}

const CHAT: Model = Model {
    repository: "mlx-community/gemma-4-e2b-it-4bit",
    revision: "238767527555cb75a05732a84dff5d6ba0dd6809",
    folder: "Gemma-4-E2B-it-4bit",
    files: &[
        ModelFile::new("config.json", 6_395),
        ModelFile::new("generation_config.json", 208),
        ModelFile::new("chat_template.jinja", 17_336),
        ModelFile::new("model.safetensors.index.json", 218_323),
        ModelFile::new("tokenizer_config.json", 2_740),
        ModelFile::verified("tokenizer.json", 32_169_626, "cc8d3a0ce36466ccc1278bf987df5f71db1719b9ca6b4118264f45cb627bfe0f"),
        ModelFile::verified("model.safetensors", 3_550_670_554, "038e39a37a7667373d2c3991375446b10c96ae1d717a68674870343db376b76e"),
    ],
};

const EMBEDDING: Model = Model {
    repository: "intfloat/multilingual-e5-small",
    revision: "614241f622f53c4eeff9890bdc4f31cfecc418b3",
    folder: "multilingual-e5-small",
    files: &[
        ModelFile::new("onnx/config.json", 653),
        ModelFile::new("onnx/special_tokens_map.json", 167),
        ModelFile::new("onnx/tokenizer_config.json", 443),
        ModelFile::verified("onnx/sentencepiece.bpe.model", 5_069_051, "cfc8146abe2a0488e9e2a0c56de7952f7c11ab059eca145a0a727afce0db2865"),
        ModelFile::verified("onnx/tokenizer.json", 17_082_730, "0b44a9d7b51c3c62626640cda0e2c2f70fdacdc25bbbd68038369d14ebdf4c39"),
        ModelFile::verified("onnx/model.onnx", 470_268_510, "ca456c06b3a9505ddfd9131408916dd79290368331e7d76bb621f1cba6bc8665"),
    ],
};

fn default_model(kind: ModelKind) -> &'static Model {
    match kind {
        ModelKind::Chat => &CHAT,
        ModelKind::Embedding => &EMBEDDING,
    }
}

fn model_root(app: &AppHandle) -> Result<PathBuf, &'static str> {
    Ok(app.path().home_dir()
        .map_err(|_| "INSTALL_DIRECTORY_UNAVAILABLE")?
        .join("Library/Application Support/DUM-E/models"))
}

fn complete(directory: &Path, model: &Model) -> bool {
    model.files.iter().all(|file| {
        fs::metadata(directory.join(file.path))
            .is_ok_and(|metadata| metadata.is_file() && metadata.len() == file.bytes)
    })
}

fn managed_installation(directory: &Path, model: &Model) -> bool {
    fs::symlink_metadata(directory).is_ok_and(|metadata| metadata.is_dir())
        && complete(directory, model)
}

fn estimate_remaining(downloaded: u64, total: u64, elapsed: Duration) -> Option<u64> {
    let minimum_sample = (total / 100).clamp(1, 1024 * 1024);
    if downloaded < minimum_sample || elapsed < Duration::from_secs(3) {
        return None;
    }
    let seconds = elapsed.as_secs_f64() * total.saturating_sub(downloaded) as f64 / downloaded as f64;
    Some(seconds.ceil() as u64)
}

async fn download(
    destination: &Path,
    model: &Model,
    token: &CancellationToken,
    progress: impl Fn(DownloadProgress),
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let client = Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(3600))
        .build()?;
    let total = model.files.iter().map(|file| file.bytes).sum::<u64>();
    let mut downloaded = 0;
    let mut last_percent = 0;
    let started = Instant::now();
    let mut last_report = started;

    for file in model.files {
        let url = format!(
            "https://huggingface.co/{}/resolve/{}/{}",
            model.repository, model.revision, file.path,
        );
        let mut response = token.run_until_cancelled(client.get(url).send())
            .await
            .ok_or("Model download cancelled")??
            .error_for_status()?;
        let target = destination.join(file.path);
        tokio::fs::create_dir_all(target.parent().expect("Model file has a parent")).await?;
        let mut output = tokio::io::BufWriter::new(tokio::fs::File::create(target).await?);
        let mut digest = file.sha256.map(|_| Sha256::new());
        let mut file_bytes = 0;

        while let Some(chunk) = token.run_until_cancelled(response.chunk())
            .await
            .ok_or("Model download cancelled")??
        {
            let count = chunk.len();
            file_bytes += count as u64;
            if file_bytes > file.bytes {
                return Err(format!("Unexpected file size: {}", file.path).into());
            }
            output.write_all(&chunk).await?;
            if let Some(digest) = &mut digest {
                digest.update(&chunk);
            }
            downloaded += count as u64;
            let percent = (downloaded * 100 / total).min(99) as u8;
            let now = Instant::now();
            if percent > last_percent || now.duration_since(last_report) >= Duration::from_secs(1) {
                progress(DownloadProgress {
                    percent,
                    remaining_seconds: estimate_remaining(downloaded, total, now.duration_since(started)),
                });
                last_percent = percent;
                last_report = now;
            }
        }

        if file_bytes != file.bytes {
            return Err(format!("Incomplete file: {}", file.path).into());
        }
        if let (Some(digest), Some(expected)) = (digest, file.sha256) {
            if format!("{:x}", digest.finalize()) != expected {
                return Err(format!("Checksum mismatch: {}", file.path).into());
            }
        }
        output.flush().await?;
        output.get_ref().sync_all().await?;
    }

    Ok(())
}

async fn install(
    root: &Path,
    model: &Model,
    replace_existing: bool,
    token: &CancellationToken,
    progress: impl Fn(DownloadProgress),
) -> Result<PathBuf, &'static str> {
    let destination = root.join(model.folder);
    if replace_existing {
        if !managed_installation(&destination, model) {
            return Err("DEFAULT_MODEL_NOT_INSTALLED");
        }
    } else {
        if complete(&destination, model) {
            progress(DownloadProgress { percent: 100, remaining_seconds: Some(0) });
            return Ok(destination);
        }
        match fs::symlink_metadata(&destination) {
            Ok(metadata) if metadata.is_dir() => {
                let mut entries = fs::read_dir(&destination).map_err(|_| "INSTALL_DIRECTORY_UNAVAILABLE")?;
                if entries.next().is_some() {
                    return Err("INSTALL_DIRECTORY_IN_USE");
                }
            }
            Ok(_) => return Err("INSTALL_DIRECTORY_IN_USE"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err("INSTALL_DIRECTORY_UNAVAILABLE"),
        }
    }

    fs::create_dir_all(root).map_err(|_| "INSTALL_DIRECTORY_UNAVAILABLE")?;
    let staging = tempfile::Builder::new()
        .prefix(".dume-download-")
        .tempdir_in(root)
        .map_err(|_| "INSTALL_DIRECTORY_UNAVAILABLE")?;
    let staged_model = staging.path().join(model.folder);
    let result = download(&staged_model, model, token, &progress).await;
    if token.is_cancelled() {
        return Err("MODEL_INSTALL_CANCELLED");
    }
    result.map_err(|error| {
        eprintln!("Model download failed for {}: {error}", model.repository);
        "MODEL_DOWNLOAD_FAILED"
    })?;
    if replace_existing {
        if !managed_installation(&destination, model) {
            return Err("DEFAULT_MODEL_NOT_INSTALLED");
        }
        swap_model_folders(&staged_model, &destination).map_err(|error| {
            eprintln!("Failed to replace model directory: {error}");
            "MODEL_REPLACE_FAILED"
        })?;
        if trash_model(&staged_model).is_err() {
            if let Err(error) = swap_model_folders(&staged_model, &destination) {
                let recovery = staging.keep();
                eprintln!("Could not restore the previous model: {error}. Recovery files at {recovery:?}");
            }
            return Err("MODEL_REPLACE_FAILED");
        }
    } else {
        fs::rename(&staged_model, &destination).map_err(|error| {
            eprintln!("Failed to publish model directory: {error}");
            "INSTALL_DIRECTORY_UNAVAILABLE"
        })?;
    }
    progress(DownloadProgress { percent: 100, remaining_seconds: Some(0) });
    Ok(destination)
}

#[tauri::command]
pub async fn install_model(
    app: AppHandle,
    kind: ModelKind,
    replace_existing: bool,
    progress: Channel<DownloadProgress>,
) -> Result<String, String> {
    let state = app.state::<InstallState>();
    let active = state.begin()?;
    let root = model_root(&app)?;
    let destination = install(&root, default_model(kind), replace_existing, &active.token, |update| {
        let _ = progress.send(update);
    }).await?;
    Ok(destination.to_string_lossy().into_owned())
}

#[cfg(target_os = "macos")]
fn swap_model_folders(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    // Both paths point into the same parent volume and stay valid for the call.
    let status = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_SWAP) };
    if status == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(target_os = "macos"))]
fn swap_model_folders(_from: &Path, _to: &Path) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

#[tauri::command]
pub fn cancel_model_install(app: AppHandle) -> Result<(), String> {
    app.state::<InstallState>().cancel().map_err(str::to_owned)
}

#[tauri::command]
pub fn default_model_installed(app: AppHandle, kind: ModelKind) -> Result<bool, String> {
    let model = default_model(kind);
    Ok(managed_installation(&model_root(&app)?.join(model.folder), model))
}

#[tauri::command]
pub async fn open_model_page(kind: ModelKind) -> Result<(), String> {
    let url = format!("https://huggingface.co/{}", default_model(kind).repository);
    async_runtime::spawn_blocking(move || {
        let opened = std::process::Command::new("/usr/bin/open").arg(url).status();
        if opened.is_ok_and(|status| status.success()) {
            Ok(())
        } else {
            Err("MODEL_PAGE_OPEN_FAILED".to_owned())
        }
    })
    .await
    .map_err(|_| "MODEL_PAGE_OPEN_FAILED".to_owned())?
}

#[cfg(target_os = "macos")]
fn trash_model(directory: &Path) -> Result<(), String> {
    use objc2_foundation::{NSFileManager, NSString, NSURL};

    let path = directory.to_str().ok_or("MODEL_REMOVE_FAILED")?;
    objc2::rc::autoreleasepool(|_| {
        let path = NSString::from_str(path);
        let url = NSURL::fileURLWithPath_isDirectory(&path, true);
        NSFileManager::defaultManager().trashItemAtURL_resultingItemURL_error(&url, None)
            .map_err(|error| {
                eprintln!("Failed to trash model directory: {error:?}");
                "MODEL_REMOVE_FAILED".to_owned()
            })
    })
}

#[cfg(not(target_os = "macos"))]
fn trash_model(_directory: &Path) -> Result<(), String> {
    Err("MODEL_REMOVE_FAILED".to_owned())
}

#[tauri::command]
pub async fn remove_default_model(app: AppHandle, kind: ModelKind) -> Result<Option<String>, String> {
    let summaries = app.state::<SummaryState>();
    let _foreground = matches!(kind, ModelKind::Chat).then(|| summaries.prioritize());
    let app = app.clone();
    async_runtime::spawn_blocking(move || {
        let install_state = app.state::<InstallState>();
        let active = install_state.0.lock().map_err(|_| "MODEL_REMOVE_FAILED")?;
        if active.is_some() {
            return Err("MODEL_INSTALL_IN_PROGRESS".to_owned());
        }
        let model = default_model(kind);
        let directory = model_root(&app)?.join(model.folder);
        if !managed_installation(&directory, model) {
            return Err("DEFAULT_MODEL_NOT_INSTALLED".to_owned());
        }
        app.state::<ModelState>().remove_under(kind, &directory, || trash_model(&directory))
    })
    .await
    .map_err(|_| "MODEL_REMOVE_FAILED".to_owned())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_for_a_speed_sample_and_estimates_remaining_time() {
        assert_eq!(estimate_remaining(500, 1000, Duration::from_secs(2)), None);
        assert_eq!(estimate_remaining(250, 1000, Duration::from_secs(10)), Some(30));
    }

    #[test]
    fn cancel_reaches_the_active_install_and_cleanup_releases_the_slot() {
        let state = InstallState::default();
        let install = state.begin().unwrap();
        state.cancel().unwrap();
        assert!(install.token.is_cancelled());
        assert!(state.begin().is_err());
        drop(install);
        assert!(!state.begin().unwrap().token.is_cancelled());
    }

    #[test]
    fn cancelled_download_removes_its_staging_folder() {
        let root = tempfile::tempdir().unwrap();
        let token = CancellationToken::new();
        token.cancel();

        let result = async_runtime::block_on(install(root.path(), &CHAT, false, &token, |_| {}));

        assert_eq!(result, Err("MODEL_INSTALL_CANCELLED"));
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_to_an_existing_model_is_not_removable() {
        const FILES: &[ModelFile] = &[ModelFile::new("model.onnx", 6)];
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("existing");
        fs::create_dir(&directory).unwrap();
        fs::write(directory.join("model.onnx"), b"sample").unwrap();
        let link = root.path().join("default");
        std::os::unix::fs::symlink(&directory, &link).unwrap();
        let model = Model {
            repository: "fixture",
            revision: "fixture",
            folder: "default",
            files: FILES,
        };

        assert!(managed_installation(&directory, &model));
        assert!(!managed_installation(&link, &model));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn replacement_exchanges_complete_folders() {
        let root = tempfile::tempdir().unwrap();
        let installed = root.path().join("installed");
        let staged = root.path().join("staged");
        fs::create_dir(&installed).unwrap();
        fs::create_dir(&staged).unwrap();
        fs::write(installed.join("model.onnx"), b"old").unwrap();
        fs::write(staged.join("model.onnx"), b"new").unwrap();

        swap_model_folders(&staged, &installed).unwrap();

        assert_eq!(fs::read(installed.join("model.onnx")).unwrap(), b"new");
        assert_eq!(fs::read(staged.join("model.onnx")).unwrap(), b"old");
    }
}
