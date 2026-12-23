use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum IpcError {
    #[error("IPC 通信失败: {0}")]
    Io(#[from] std::io::Error),
    #[error("IPC JSON 序列化失败: {0}")]
    Json(#[from] serde_json::Error),
    #[error("当前平台 IPC 服务尚未在真机实现: {0}")]
    Unsupported(&'static str),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum IpcCommand {
    Open {
        menu: Option<String>,
        x: Option<f64>,
        y: Option<f64>,
        centered: bool,
        preview: bool,
        #[serde(default)]
        hold_mod: bool,
    },
    Toggle {
        menu: Option<String>,
    },
    Close,
    ReloadConfig,
    OpenPrefs,
    Status,
    Stop,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcResponse {
    pub ok: bool,
    pub message: String,
    #[serde(default)]
    pub visible: bool,
    #[serde(default)]
    pub backend: String,
}

impl IpcResponse {
    pub fn ok(message: impl Into<String>, visible: bool, backend: impl Into<String>) -> Self {
        Self {
            ok: true,
            message: message.into(),
            visible,
            backend: backend.into(),
        }
    }

    pub fn err(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            message: message.into(),
            visible: false,
            backend: String::new(),
        }
    }
}

pub fn ipc_socket_path() -> PathBuf {
    #[cfg(unix)]
    {
        if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR") {
            return PathBuf::from(dir).join("halomenu.sock");
        }
        let user = std::env::var("USER").unwrap_or_else(|_| "user".to_string());
        std::env::temp_dir().join(format!("halomenu-{user}.sock"))
    }
    #[cfg(windows)]
    {
        let user = std::env::var("USERNAME").unwrap_or_else(|_| "user".to_string());
        PathBuf::from(format!(r"\\.\pipe\halomenu-{user}"))
    }
}

#[cfg(unix)]
pub fn send_command(cmd: &IpcCommand) -> Result<IpcResponse, IpcError> {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;

    let path = ipc_socket_path();
    let mut stream = UnixStream::connect(&path)?;
    let line = serde_json::to_string(cmd)?;
    stream.write_all(line.as_bytes())?;
    stream.write_all(b"\n")?;
    stream.flush()?;

    let mut reader = BufReader::new(stream);
    let mut reply = String::new();
    reader.read_line(&mut reply)?;
    let resp: IpcResponse = serde_json::from_str(reply.trim())?;
    Ok(resp)
}

#[cfg(windows)]
pub fn send_command(cmd: &IpcCommand) -> Result<IpcResponse, IpcError> {
    use std::fs::OpenOptions;
    use std::io::{BufRead, BufReader, Write};

    let path = ipc_socket_path();
    let mut pipe = OpenOptions::new().read(true).write(true).open(&path)?;
    let line = serde_json::to_string(cmd)?;
    pipe.write_all(line.as_bytes())?;
    pipe.write_all(b"\n")?;
    pipe.flush()?;

    let mut reader = BufReader::new(pipe);
    let mut reply = String::new();
    reader.read_line(&mut reply)?;
    let resp: IpcResponse = serde_json::from_str(reply.trim())?;
    Ok(resp)
}

/// Starts a background IPC listener thread that forwards incoming commands via `on_cmd`.
#[cfg(unix)]
pub fn spawn_server<F>(on_cmd: F) -> Result<std::thread::JoinHandle<()>, IpcError>
where
    F: Fn(IpcCommand) -> IpcResponse + Send + Sync + 'static,
{
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;

    let path = ipc_socket_path();
    if path.exists() {
        let _ = std::fs::remove_file(&path);
    }
    let listener = UnixListener::bind(&path)?;

    let handle = std::thread::Builder::new()
        .name("halomenu-ipc".to_string())
        .spawn(move || {
            for conn in listener.incoming() {
                match conn {
                    Ok(mut stream) => {
                        let mut line = String::new();
                        let read_res = BufReader::new(&stream).read_line(&mut line);
                        if read_res.is_ok() && !line.trim().is_empty() {
                            let resp = match serde_json::from_str::<IpcCommand>(line.trim()) {
                                Ok(cmd) => on_cmd(cmd),
                                Err(e) => IpcResponse::err(format!("无效 IPC 指令: {e}")),
                            };
                            if let Ok(json) = serde_json::to_string(&resp) {
                                let _ = stream.write_all(json.as_bytes());
                                let _ = stream.write_all(b"\n");
                                let _ = stream.flush();
                            }
                            if matches!(serde_json::from_str::<IpcCommand>(line.trim()), Ok(IpcCommand::Stop)) {
                                break;
                            }
                        }
                    }
                    Err(e) => {
                        tracing::warn!("IPC accept error: {e}");
                    }
                }
            }
            let _ = std::fs::remove_file(&path);
        })?;
    Ok(handle)
}

#[cfg(windows)]
pub fn spawn_server<F>(_on_cmd: F) -> Result<std::thread::JoinHandle<()>, IpcError>
where
    F: Fn(IpcCommand) -> IpcResponse + Send + Sync + 'static,
{
    Err(IpcError::Unsupported("Windows Named Pipe 服务端需在 Windows 真机接入 winapi/windows-sys"))
}
