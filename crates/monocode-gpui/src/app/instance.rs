//! One app, many windows: launching again opens a window in the running app,
//! so every window shows the same live sessions instead of a second copy.
//!
//! std has no Unix sockets on Windows, so there the app listens on loopback
//! and keeps the socket path open as a file holding `<port> <token>`.
#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};
use std::{
    io::{BufRead, BufReader, Write},
    path::Path,
};

/// Ask a running app for a new window; true when one answered.
#[cfg(unix)]
pub(crate) fn hand_off(socket: &Path) -> bool {
    UnixStream::connect(socket)
        .and_then(|mut stream| stream.write_all(b"window\n"))
        .is_ok()
}

/// Listen for later launches, one window request each.
#[cfg(unix)]
pub(crate) fn listen(socket: &Path) -> Option<async_channel::Receiver<()>> {
    // No app answered `hand_off`, so a socket file here is left from a crash.
    // shortcut: two launches in the same instant can both get here; the later
    // one wins the socket. A lock file if that ever shows up.
    let _ = std::fs::remove_file(socket);
    let listener = UnixListener::bind(socket)
        .map_err(|error| eprintln!("Cannot listen for new windows: {error}"))
        .ok()?;
    let (sender, requests) = async_channel::unbounded();
    std::thread::Builder::new()
        .name("new-windows".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut line = String::new();
                if BufReader::new(stream).read_line(&mut line).is_ok()
                    && line.trim() == "window"
                    && sender.send_blocking(()).is_err()
                {
                    break;
                }
            }
        })
        .ok()?;
    Some(requests)
}

/// Ask a running app for a new window; true when one answered.
#[cfg(windows)]
pub(crate) fn hand_off(socket: &Path) -> bool {
    // The running app keeps the file open without write sharing, so a file
    // that opens for writing is left from a crash. Windows takes two seconds
    // to refuse a connection to its old port, so don't try one.
    if std::fs::OpenOptions::new().write(true).open(socket).is_ok() {
        return false;
    }
    let Ok(text) = std::fs::read_to_string(socket) else {
        return false;
    };
    let Some((port, token)) = text.split_once(' ') else {
        return false;
    };
    let Ok(port) = port.parse::<u16>() else {
        return false;
    };
    std::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
        .and_then(|mut stream| stream.write_all(format!("{token} window\n").as_bytes()))
        .is_ok()
}

/// Listen for later launches, one window request each. Any local user can
/// reach a loopback port, so a request must carry the token from the file,
/// which only this user can read.
#[cfg(windows)]
pub(crate) fn listen(socket: &Path) -> Option<async_channel::Receiver<()>> {
    use std::hash::{BuildHasher, RandomState};
    use std::io::Read;
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 1;
    let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .map_err(|error| eprintln!("Cannot listen for new windows: {error}"))
        .ok()?;
    let port = listener.local_addr().ok()?.port();
    // std seeds each RandomState's keys from the OS's random source.
    let token = format!(
        "{:016x}{:016x}",
        RandomState::new().hash_one(0),
        RandomState::new().hash_one(1)
    );
    // No app answered `hand_off`, so a file here is left from a crash and is
    // replaced. Others can read it but not write it while this app runs.
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .share_mode(FILE_SHARE_READ)
        .open(socket)
        .and_then(|mut file| {
            file.write_all(format!("{port} {token}").as_bytes())
                .map(|_| file)
        })
        .map_err(|error| eprintln!("Cannot listen for new windows: {error}"))
        .ok()?;
    let expected = format!("{token} window");
    let (sender, requests) = async_channel::unbounded();
    std::thread::Builder::new()
        .name("new-windows".into())
        .spawn(move || {
            let _held = file;
            for stream in listener.incoming().flatten() {
                // A local process that connects and stays silent, or sends
                // an endless line, must not hold up later launches.
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                let mut line = String::new();
                if BufReader::new(stream.take(256))
                    .read_line(&mut line)
                    .is_ok()
                    && line.trim() == expected
                    && sender.send_blocking(()).is_err()
                {
                    break;
                }
            }
        })
        .ok()?;
    Some(requests)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_launch_reaches_the_first_and_a_stale_socket_is_replaced() {
        let dir = std::env::temp_dir().join(format!("monocode-instance-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("app.sock");
        std::fs::write(&socket, b"").unwrap();
        assert!(!hand_off(&socket), "nothing listens on a stale file");
        let requests = listen(&socket).unwrap();
        assert!(hand_off(&socket));
        assert_eq!(requests.recv_blocking(), Ok(()));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(windows)]
    #[test]
    fn a_request_without_the_token_opens_no_window() {
        let dir = std::env::temp_dir().join(format!("monocode-token-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("app.sock");
        let requests = listen(&socket).unwrap();
        let text = std::fs::read_to_string(&socket).unwrap();
        let port: u16 = text.split_once(' ').unwrap().0.parse().unwrap();
        std::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
            .unwrap()
            .write_all(b"window\n")
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(requests.try_recv().is_err());
        assert!(hand_off(&socket));
        assert_eq!(requests.recv_blocking(), Ok(()));
    }
}
