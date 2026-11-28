use super::{launch::report_launch_stage, LaunchPlan, LaunchProgressCallback, LaunchStage};
use crate::{LauncherError, LauncherResult};
use std::{path::PathBuf, process::Stdio};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
    process::{Child, Command},
    sync::mpsc,
    task::JoinHandle,
};

pub(crate) const MAX_SINGLE_LOG_BYTES: u64 = 16 * 1024 * 1024;
pub(crate) const LOG_TAIL_KEEP_BYTES: u64 = 8 * 1024 * 1024;
const LOG_TRUNCATION_NOTICE: &[u8] =
    b"[TRUNCATED: launcher log exceeded size limit; keeping latest tail]\n";

#[derive(Debug, Clone)]
pub struct ProcessExit {
    pub code: Option<i32>,
    pub success: bool,
    pub log_path: PathBuf,
    pub log_error: Option<String>,
}

pub struct GameProcess {
    child: Child,
    game_directory: PathBuf,
    active_native: Option<String>,
    log_path: PathBuf,
    pumps: Vec<JoinHandle<std::io::Result<()>>>,
    logger: JoinHandle<std::io::Result<()>>,
    _instance_lock: Option<std::fs::File>,
}

impl GameProcess {
    pub fn id(&self) -> Option<u32> {
        self.child.id()
    }
    pub fn log_path(&self) -> &std::path::Path {
        &self.log_path
    }
    pub async fn kill(&mut self) -> LauncherResult<()> {
        Ok(self.child.kill().await?)
    }

    /// 消费 stdout/stderr 的任务与 wait 并行运行，避免管道写满导致 Java 卡死。
    pub async fn wait(mut self) -> LauncherResult<ProcessExit> {
        let status = self.child.wait().await?;
        let mut log_errors = Vec::new();
        for pump in self.pumps {
            match pump.await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => log_errors.push(error.to_string()),
                Err(error) => log_errors.push(error.to_string()),
            }
        }
        match self.logger.await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => log_errors.push(error.to_string()),
            Err(error) => log_errors.push(error.to_string()),
        }
        if self._instance_lock.is_some() {
            let game_directory = self.game_directory;
            let active_native = self.active_native;
            let active_log = self
                .log_path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned());
            let _ = tokio::task::spawn_blocking(move || {
                let protect = super::cleanup::CleanupProtect {
                    active_native: active_native.as_deref(),
                    active_log: active_log.as_deref(),
                };
                super::cleanup::sweep_launcher_dir(&game_directory, &protect);
            })
            .await;
        }
        Ok(ProcessExit {
            code: status.code(),
            success: status.success(),
            log_path: self.log_path,
            log_error: (!log_errors.is_empty()).then(|| log_errors.join("; ")),
        })
    }
}

pub(crate) async fn spawn_with_progress<F>(
    plan: LaunchPlan,
    prepare: F,
    on_progress: Option<LaunchProgressCallback>,
) -> LauncherResult<GameProcess>
where
    F: FnOnce(&std::path::Path) -> LauncherResult<()> + Send + 'static,
{
    // 再检查已有父目录，避免 prepare 与执行之间目录被替换为越界链接。
    super::layout::checked_join(&plan.game_directory, std::path::Path::new(".launcher"))?;
    super::layout::checked_join(
        &plan.game_directory,
        &std::path::PathBuf::from(format!(
            ".launcher/natives/{}",
            plan.natives_directory
                .file_name()
                .unwrap()
                .to_string_lossy()
        )),
    )?;
    super::layout::checked_join(
        &plan.game_directory,
        &std::path::PathBuf::from(format!(
            ".launcher/logs/{}",
            plan.log_path.file_name().unwrap().to_string_lossy()
        )),
    )?;
    let native_path = plan.natives_directory.clone();
    let instance_lock = crate::service::instance_write::files::lock(&plan.game_directory)
        .map_err(|e| LauncherError::InvalidMetadata(e.to_string()))?;
    report_launch_stage(on_progress.as_ref(), LaunchStage::PreparingEnvironment);
    let game_directory = plan.game_directory.clone();
    tokio::task::spawn_blocking(move || prepare(&game_directory))
        .await
        .map_err(|e| LauncherError::Internal(e.to_string()))??;
    let archives = plan.natives;
    let cached = super::natives::is_valid_cache(&native_path, &plan.natives_fingerprint);
    report_launch_stage(
        on_progress.as_ref(),
        LaunchStage::ExtractingNatives {
            total: if cached { 0 } else { archives.len() },
        },
    );
    let native_fingerprint = plan.natives_fingerprint.clone();
    tokio::task::spawn_blocking(move || {
        super::natives::ensure_extracted(&archives, &native_path, &native_fingerprint)
    })
    .await
    .map_err(|e| LauncherError::Internal(e.to_string()))??;
    let active_native = plan
        .natives_directory
        .file_name()
        .map(|n| n.to_string_lossy().into_owned());
    let active_log = plan
        .log_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned());
    let sweep_dir = plan.game_directory.clone();
    let sweep_native = active_native.clone();
    let sweep_log = active_log.clone();
    tokio::task::spawn_blocking(move || {
        let protect = super::cleanup::CleanupProtect {
            active_native: sweep_native.as_deref(),
            active_log: sweep_log.as_deref(),
        };
        super::cleanup::sweep_launcher_dir(&sweep_dir, &protect);
    })
    .await
    .map_err(|e| LauncherError::Internal(e.to_string()))?;
    tokio::fs::create_dir_all(plan.log_path.parent().unwrap()).await?;
    let file = tokio::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&plan.log_path)
        .await?;
    report_launch_stage(on_progress.as_ref(), LaunchStage::SpawningProcess);
    let mut command = Command::new(&plan.executable);
    command
        .args(&plan.arguments)
        .current_dir(&plan.game_directory)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    // 禁止用户环境变量偷偷注入 JVM agent/选项；Java 的其余运行环境正常继承。
    for name in [
        "JAVA_TOOL_OPTIONS",
        "_JAVA_OPTIONS",
        "JDK_JAVA_OPTIONS",
        "CLASSPATH",
    ] {
        command.env_remove(name);
    }
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    let mut child = command.spawn()?;
    let (sender, receiver) = mpsc::channel::<Vec<u8>>(32);
    let logger = tokio::spawn(write_bounded_log(
        file,
        receiver,
        MAX_SINGLE_LOG_BYTES,
        LOG_TAIL_KEEP_BYTES,
    ));
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let a = tokio::spawn(pump(stdout, sender.clone(), plan.secrets.clone()));
    let b = tokio::spawn(pump(stderr, sender, plan.secrets));
    Ok(GameProcess {
        _instance_lock: Some(instance_lock),
        child,
        game_directory: plan.game_directory,
        active_native,
        log_path: plan.log_path,
        pumps: vec![a, b],
        logger,
    })
}

async fn write_bounded_log(
    mut file: tokio::fs::File,
    mut receiver: mpsc::Receiver<Vec<u8>>,
    max_bytes: u64,
    keep_tail_bytes: u64,
) -> std::io::Result<()> {
    let keep_limit = keep_tail_bytes.min(max_bytes) as usize;
    let mut written = 0_u64;
    while let Some(bytes) = receiver.recv().await {
        if bytes.is_empty() {
            continue;
        }
        if written.saturating_add(bytes.len() as u64) <= max_bytes {
            file.write_all(&bytes).await?;
            written += bytes.len() as u64;
            continue;
        }

        let notice = if LOG_TRUNCATION_NOTICE.len() <= keep_limit {
            LOG_TRUNCATION_NOTICE
        } else {
            &[][..]
        };
        let budget = keep_limit.saturating_sub(notice.len());

        let mut tail = if bytes.len() >= budget {
            let start = bytes.len() - budget;
            let mut slice = &bytes[start..];
            if start > 0 {
                if let Some(pos) = slice.iter().position(|b| *b == b'\n') {
                    slice = &slice[pos + 1..];
                }
            }
            slice.to_vec()
        } else {
            let from_existing = budget - bytes.len();
            let seek_pos = written.saturating_sub(from_existing as u64);
            file.flush().await?;
            file.seek(std::io::SeekFrom::Start(seek_pos)).await?;
            let mut existing = Vec::with_capacity(from_existing);
            (&mut file)
                .take(from_existing as u64)
                .read_to_end(&mut existing)
                .await?;
            let existing_slice = if seek_pos > 0 {
                existing
                    .iter()
                    .position(|b| *b == b'\n')
                    .map(|pos| &existing[pos + 1..])
                    .unwrap_or(&existing)
            } else {
                &existing
            };
            let mut combined = Vec::with_capacity(existing_slice.len() + bytes.len());
            combined.extend_from_slice(existing_slice);
            combined.extend_from_slice(&bytes);
            combined
        };

        if tail.len() > budget {
            let excess = tail.len() - budget;
            tail.drain(..excess);
        }

        file.seek(std::io::SeekFrom::Start(0)).await?;
        file.set_len(0).await?;
        if !notice.is_empty() {
            file.write_all(notice).await?;
        }
        if !tail.is_empty() {
            file.write_all(&tail).await?;
        }
        written = (notice.len() + tail.len()) as u64;
    }
    file.flush().await
}

async fn pump(
    mut input: impl AsyncRead + Unpin,
    sender: mpsc::Sender<Vec<u8>>,
    secrets: Vec<String>,
) -> std::io::Result<()> {
    let secrets: Vec<_> = secrets
        .into_iter()
        .filter(|s| !s.is_empty())
        .map(String::into_bytes)
        .collect();
    let mut pending = Vec::new();
    let mut chunk = [0_u8; 8192];
    loop {
        let count = input.read(&mut chunk).await?;
        pending.extend_from_slice(&chunk[..count]);
        let (output, consumed) = redact_chunk(&pending, &secrets, count == 0);
        pending.drain(..consumed);
        if !output.is_empty() && sender.send(output).await.is_err() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "启动日志写入任务已停止",
            ));
        }
        if count == 0 {
            break;
        }
    }
    Ok(())
}

fn redact_chunk(input: &[u8], secrets: &[Vec<u8>], eof: bool) -> (Vec<u8>, usize) {
    let mut result = Vec::new();
    let mut i = 0;
    while i < input.len() {
        if let Some(secret) = secrets.iter().find(|s| input[i..].starts_with(s)) {
            result.extend_from_slice(b"[REDACTED]");
            i += secret.len();
        } else if !eof && secrets.iter().any(|s| s.starts_with(&input[i..])) {
            break;
        } else {
            result.push(input[i]);
            i += 1;
        }
    }
    (result, i)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn real_process_exit_preserves_status_and_flushes_redacted_log() {
        for code in [0, 7] {
            let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../target/process-exit-tests")
                .join(uuid::Uuid::new_v4().to_string());
            tokio::fs::create_dir_all(&directory).await.unwrap();
            #[cfg(windows)]
            let (executable, arguments) = (
                PathBuf::from("cmd.exe"),
                vec![
                    "/D".into(),
                    "/C".into(),
                    format!("echo secret-token & echo Error: fixture & exit /b {code}"),
                ],
            );
            #[cfg(not(windows))]
            let (executable, arguments) = (
                PathBuf::from("sh"),
                vec![
                    "-c".into(),
                    format!("printf 'secret-token\\nError: fixture\\n'; exit {code}"),
                ],
            );
            let log_path = directory.join(".launcher/logs/run.log");
            let natives_fingerprint = crate::runtime::natives::fingerprint(&[]).unwrap();
            let process = spawn_with_progress(LaunchPlan {
                executable,
                arguments,
                game_directory: directory.clone(),
                natives_directory: directory.join(".launcher/natives/run"),
                natives_fingerprint,
                log_path: log_path.clone(),
                natives: vec![],
                secrets: vec!["secret-token".into()],
            }, |_| Ok(()), None)
            .await
            .unwrap();
            assert!(crate::service::instance_write::files::lock(&directory).is_err());
            let exit = tokio::time::timeout(std::time::Duration::from_secs(10), process.wait())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(exit.code, Some(code));
            assert!(crate::service::instance_write::files::lock(&directory).is_ok());
            assert_eq!(exit.success, code == 0);
            assert!(exit.log_error.is_none());
            let text = tokio::fs::read_to_string(log_path).await.unwrap();
            assert!(text.contains("Error: fixture"));
            assert!(text.contains("[REDACTED]"));
            assert!(!text.contains("secret-token"));
        }
    }

    #[tokio::test]
    async fn logging_failure_does_not_hide_abnormal_exit() {
        #[cfg(windows)]
        let child = Command::new("cmd.exe")
            .args(["/D", "/C", "exit /b 9"])
            .creation_flags(0x08000000)
            .spawn()
            .unwrap();
        #[cfg(not(windows))]
        let child = Command::new("sh").args(["-c", "exit 9"]).spawn().unwrap();
        let process = GameProcess {
            _instance_lock: None,
            child,
            game_directory: ".".into(),
            active_native: None,
            log_path: "fixture.log".into(),
            pumps: vec![],
            logger: tokio::spawn(async { Err(std::io::Error::other("fixture log failure")) }),
        };
        let exit = process.wait().await.unwrap();
        assert_eq!(exit.code, Some(9));
        assert!(!exit.success);
        assert!(exit.log_error.unwrap().contains("fixture log failure"));
    }

    #[tokio::test]
    async fn redacts_secrets_across_chunks_without_waiting_for_newlines() {
        let (mut writer, reader) = tokio::io::duplex(64);
        let (sender, mut receiver) = mpsc::channel(8);
        let reader_task = tokio::spawn(pump(reader, sender, vec!["secret-token".into()]));
        writer.write_all(b"prefix secret-").await.unwrap();
        assert_eq!(receiver.recv().await.unwrap(), b"prefix ");
        writer.write_all(b"token suffix").await.unwrap();
        writer.shutdown().await.unwrap();
        reader_task.await.unwrap().unwrap();
        let mut result = Vec::new();
        while let Some(bytes) = receiver.recv().await {
            result.extend(bytes);
        }
        assert_eq!(result, b"[REDACTED] suffix");
    }

    #[tokio::test]
    async fn bounded_log_rolls_tail_when_exceeding_max_bytes() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/logroll-tests")
            .join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("run.log");
        let file = tokio::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .await
            .unwrap();
        let (sender, receiver) = mpsc::channel(16);
        let task = tokio::spawn(write_bounded_log(file, receiver, 512, 256));

        for i in 0..20 {
            sender
                .send(format!("old log line {i:03} padding padding padding\n").into_bytes())
                .await
                .unwrap();
        }
        sender
            .send(b"FATAL CRASH: java.lang.OutOfMemoryError: tail\n".to_vec())
            .await
            .unwrap();
        drop(sender);
        task.await.unwrap().unwrap();

        let content = tokio::fs::read_to_string(&path).await.unwrap();
        assert!(content.len() <= 512, "len={}", content.len());
        assert!(content.starts_with("[TRUNCATED:"));
        assert!(content.contains("FATAL CRASH: java.lang.OutOfMemoryError: tail"));

        let _ = std::fs::remove_dir_all(dir);
    }
}
