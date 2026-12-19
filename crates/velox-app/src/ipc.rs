use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use velox_core::{ConflictPolicy, Operation};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum IpcCommand {
    Enqueue {
        operation: Operation,
        sources: Vec<PathBuf>,
        destination: Option<PathBuf>,
        verify: Option<bool>,
        conflict: Option<ConflictPolicy>,
    },
    Focus,
}

pub struct IpcServer {
    rx: Receiver<IpcCommand>,
}

impl IpcServer {
    pub fn try_recv(&self) -> Option<IpcCommand> {
        self.rx.try_recv().ok()
    }
}

#[cfg(unix)]
fn socket_path() -> PathBuf {
    if let Some(dir) = dirs::runtime_dir() {
        return dir.join("velox.sock");
    }
    let uid = unsafe { libc::geteuid() };
    std::env::temp_dir().join(format!("velox-{uid}.sock"))
}

#[cfg(unix)]
pub fn try_send_command(cmd: &IpcCommand) -> bool {
    use std::os::unix::net::UnixStream;
    let path = socket_path();
    let Ok(mut stream) = UnixStream::connect(path) else {
        return false;
    };
    let Ok(mut line) = serde_json::to_string(cmd) else {
        return false;
    };
    line.push('\n');
    stream.write_all(line.as_bytes()).is_ok()
}

#[cfg(unix)]
pub fn start_server() -> Option<IpcServer> {
    use std::os::unix::net::UnixListener;
    let path = socket_path();
    if path.exists() {
        // Remove stale socket only if nobody is listening.
        if std::os::unix::net::UnixStream::connect(&path).is_ok() {
            return None;
        }
        let _ = std::fs::remove_file(&path);
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let listener = UnixListener::bind(&path).ok()?;
    let (tx, rx) = mpsc::channel();

    thread::Builder::new()
        .name("velox-ipc-server".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let reader = BufReader::new(stream);
                for line in reader.lines().map_while(Result::ok) {
                    if let Ok(cmd) = serde_json::from_str::<IpcCommand>(&line) {
                        let _ = tx.send(cmd);
                    }
                }
            }
        })
        .ok()?;

    Some(IpcServer { rx })
}

#[cfg(target_os = "windows")]
fn port_file_path() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("velox")
        .join("ipc.port")
}

#[cfg(target_os = "windows")]
pub fn try_send_command(cmd: &IpcCommand) -> bool {
    use std::net::TcpStream;
    let Ok(port_str) = std::fs::read_to_string(port_file_path()) else {
        return false;
    };
    let Ok(port) = port_str.trim().parse::<u16>() else {
        return false;
    };
    let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) else {
        return false;
    };
    let Ok(mut line) = serde_json::to_string(cmd) else {
        return false;
    };
    line.push('\n');
    stream.write_all(line.as_bytes()).is_ok()
}

#[cfg(target_os = "windows")]
pub fn start_server() -> Option<IpcServer> {
    use std::net::TcpListener;
    let listener = TcpListener::bind(("127.0.0.1", 0)).ok()?;
    let port = listener.local_addr().ok()?.port();
    let pfile = port_file_path();
    if let Some(parent) = pfile.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(&pfile, port.to_string());

    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("velox-ipc-server".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let reader = BufReader::new(stream);
                for line in reader.lines().map_while(Result::ok) {
                    if let Ok(cmd) = serde_json::from_str::<IpcCommand>(&line) {
                        let _ = tx.send(cmd);
                    }
                }
            }
        })
        .ok()?;

    Some(IpcServer { rx })
}

#[cfg(not(any(unix, target_os = "windows")))]
pub fn try_send_command(_cmd: &IpcCommand) -> bool {
    false
}

#[cfg(not(any(unix, target_os = "windows")))]
pub fn start_server() -> Option<IpcServer> {
    None
}
