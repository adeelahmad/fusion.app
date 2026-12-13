//! The API's file socket (api_socket, web/server.py `_unix_socket` and `_serve_with_pipe`): besides its
//! port, the API answers on a socket only this user can open, which `pytts serve`'s web app talks to.
//! On Unix a socket file (`api.sock` beside the catalogue for `auto`): a stale one left by a crash is
//! replaced, one another API answers on is left alone. On Windows a named pipe of this user
//! (`\\.\pipe\pytts-api-<user>`); one that can't be made is said and the port still works.

use std::future::Future;

/// What the socket is called in messages.
#[cfg(unix)]
pub const KIND: &str = "file socket";
#[cfg(windows)]
pub const KIND: &str = "named pipe";

/// An open, listening file socket (or named pipe).
pub struct FileSocket {
    #[cfg(unix)]
    listener: tokio::net::UnixListener,
    #[cfg(windows)]
    listener: pipe::PipeListener,
    path: String,
}

impl FileSocket {
    /// `_unix_socket(path)`: listening, for this user only (0600, made with umask 0177).
    #[cfg(unix)]
    pub fn open(path: &str) -> Result<FileSocket, String> {
        use std::os::unix::fs::{FileTypeExt, PermissionsExt};
        let p = std::path::Path::new(path);
        if let Some(dir) = p.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        if let Ok(meta) = std::fs::symlink_metadata(p) {
            if !meta.file_type().is_socket() {
                return Err(format!(
                    "{path} is there and isn't a socket: set api_socket to another path"
                ));
            }
            match std::os::unix::net::UnixStream::connect(p) {
                Ok(_) => {
                    return Err(format!(
                        "the file socket {path} is in use (another fusion api is running?)"
                    ));
                }
                // left by an API that was killed: nobody answers on it
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::NotFound
                    ) =>
                {
                    let _ = std::fs::remove_file(p);
                }
                Err(e) => return Err(format!("{path}: {e}")),
            }
        }
        let old = nix::sys::stat::umask(nix::sys::stat::Mode::from_bits_truncate(0o177));
        let bound = std::os::unix::net::UnixListener::bind(p);
        nix::sys::stat::umask(old);
        let listener = bound.map_err(|e| format!("{path}: {e}"))?;
        let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600));
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("{path}: {e}"))?;
        let listener =
            tokio::net::UnixListener::from_std(listener).map_err(|e| format!("{path}: {e}"))?;
        Ok(FileSocket {
            listener,
            path: path.to_string(),
        })
    }

    /// The named pipe `path` (`\\.\pipe\...`), its first instance made (only this machine's clients).
    #[cfg(windows)]
    pub fn open(path: &str) -> Result<FileSocket, String> {
        Ok(FileSocket {
            listener: pipe::PipeListener::new(path).map_err(|e| e.to_string())?,
            path: path.to_string(),
        })
    }

    /// Serves `app` on it until `done` is cancelled; the socket file is gone when the future ends.
    pub fn serve(
        self,
        app: axum::Router,
        done: tokio_util::sync::CancellationToken,
    ) -> impl Future<Output = ()> {
        let FileSocket { listener, path } = self;
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async move { done.cancelled().await })
                .await;
        });
        async move {
            let _ = task.await;
            if cfg!(unix) {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
}

/// The API's named pipe on Windows: a listener axum serves, a new instance of the pipe made as each
/// client connects (as aiohttp's NamedPipeSite does).
#[cfg(windows)]
pub mod pipe {
    use std::time::Duration;

    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};

    pub struct PipeListener {
        name: String,
        next: NamedPipeServer,
    }

    impl PipeListener {
        pub fn new(name: &str) -> std::io::Result<PipeListener> {
            let next = ServerOptions::new()
                .first_pipe_instance(true)
                .reject_remote_clients(true)
                .create(name)?;
            Ok(PipeListener {
                name: name.to_string(),
                next,
            })
        }
    }

    impl axum::serve::Listener for PipeListener {
        type Io = NamedPipeServer;
        type Addr = String;

        async fn accept(&mut self) -> (Self::Io, Self::Addr) {
            loop {
                if self.next.connect().await.is_ok() {
                    match ServerOptions::new()
                        .reject_remote_clients(true)
                        .create(&self.name)
                    {
                        Ok(fresh) => {
                            let connected = std::mem::replace(&mut self.next, fresh);
                            return (connected, self.name.clone());
                        }
                        Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
                    }
                } else {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        }

        fn local_addr(&self) -> std::io::Result<Self::Addr> {
            Ok(self.name.clone())
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_socket_is_this_users_and_a_stale_one_is_replaced() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("pytts-socket-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("api.sock");
        let at = path.to_string_lossy().into_owned();
        // a file that isn't a socket is left alone
        std::fs::create_dir_all(&dir).unwrap_or_default();
        std::fs::write(&path, "x").unwrap_or_default();
        let err = FileSocket::open(&at).err().unwrap_or_default();
        assert!(
            err.ends_with("is there and isn't a socket: set api_socket to another path"),
            "{err}"
        );
        let _ = std::fs::remove_file(&path);
        // a stale socket (nobody listening) is replaced
        drop(std::os::unix::net::UnixListener::bind(&path));
        let socket = FileSocket::open(&at).ok();
        assert!(socket.is_some());
        let mode = std::fs::metadata(&path)
            .map(|m| m.permissions().mode() & 0o777)
            .unwrap_or(0);
        assert_eq!(mode, 0o600);
        // one in use isn't
        let err = FileSocket::open(&at).err().unwrap_or_default();
        assert!(
            err.contains("is in use (another fusion api is running?)"),
            "{err}"
        );
        // served, then gone when stopped
        let done = tokio_util::sync::CancellationToken::new();
        let app = axum::Router::new().route("/api/x", axum::routing::get(|| async { "ok" }));
        let served = socket.map(|s| s.serve(app, done.clone()));
        let mut stream = tokio::net::UnixStream::connect(&path).await.ok();
        if let Some(s) = stream.as_mut() {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let _ = s
                .write_all(b"GET /api/x HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                .await;
            let mut answer = String::new();
            let _ = s.read_to_string(&mut answer).await;
            assert!(
                answer.starts_with("HTTP/1.1 200") && answer.ends_with("ok"),
                "{answer}"
            );
        }
        done.cancel();
        if let Some(served) = served {
            served.await;
        }
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
