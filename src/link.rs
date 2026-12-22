//! 動いている nvim への接続 (:restart / :connect)。名前付きパイプか TCP。

use std::fs::File;
use std::io::{Error, ErrorKind, Read, Result, Write};
use std::net::TcpStream;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_PIPE_BUSY, HANDLE};
use windows::Win32::Storage::FileSystem::{ReadFile, WriteFile, FILE_FLAG_OVERLAPPED, SECURITY_IDENTIFICATION};
use windows::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows::Win32::System::Threading::CreateEventW;
use windows::Win32::System::IO::{GetOverlappedResult, OVERLAPPED};

/// パイプがまだない・空きがないときに待つ長さ
const PIPE_WAIT: Duration = Duration::from_secs(2);
const TCP_WAIT: Duration = Duration::from_secs(10);

pub struct Conn {
    pub reader: Box<dyn Read + Send>,
    pub writer: Box<dyn Write + Send>,
    /// 相手のプロセス id (パイプのときだけ)
    pub pid: Option<u32>,
}

/// host:port なら TCP。nvim と同じく、最後の : の後ろが数字で、パスの区切りを含まないもの
pub fn is_tcp(addr: &str) -> bool {
    match addr.rsplit_once(':') {
        Some((host, port)) => !host.is_empty() && !host.contains(['\\', '/']) && port.parse::<u16>().is_ok(),
        None => false,
    }
}

pub fn connect(addr: &str) -> Result<Conn> {
    if is_tcp(addr) {
        let s = connect_tcp(addr)?;
        let _ = s.set_nodelay(true);
        return Ok(Conn { reader: Box::new(s.try_clone()?), writer: Box::new(s), pid: None });
    }
    let f = open_pipe(addr)?;
    let mut pid = 0u32;
    let pid = unsafe { GetNamedPipeServerProcessId(HANDLE(f.as_raw_handle() as *mut _), &mut pid) }.ok().map(|_| pid);
    let f = Arc::new(f);
    Ok(Conn { reader: Box::new(PipeIo::new(f.clone())?), writer: Box::new(PipeIo::new(f)?), pid })
}

fn connect_tcp(addr: &str) -> Result<TcpStream> {
    use std::net::ToSocketAddrs;
    let mut last = Error::new(ErrorKind::NotFound, "アドレスが見つかりません");
    for a in addr.to_socket_addrs()? {
        match TcpStream::connect_timeout(&a, TCP_WAIT) {
            Ok(s) => return Ok(s),
            Err(e) => last = e,
        }
    }
    Err(last)
}

fn open_pipe(addr: &str) -> Result<File> {
    let start = Instant::now();
    loop {
        let r = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(FILE_FLAG_OVERLAPPED.0)
            // 相手のプロセスに、こちらの権限で動くことを許さない
            .security_qos_flags(SECURITY_IDENTIFICATION.0)
            .open(addr);
        match r {
            Err(e)
                if start.elapsed() < PIPE_WAIT
                    && (e.kind() == ErrorKind::NotFound || e.raw_os_error() == Some(ERROR_PIPE_BUSY.0 as i32)) =>
            {
                std::thread::sleep(Duration::from_millis(50));
            }
            r => return r,
        }
    }
}

/// 名前付きパイプの読み書きの片側。
/// 普通に開いたパイプは、読み取りを待っているあいだ同じパイプへの書き込みも待たされて固まるので、
/// 重ね合わせ (overlapped) で開き、読む側と書く側がそれぞれのイベントで完了を待つ
struct PipeIo {
    pipe: Arc<File>,
    event: HANDLE,
}

// イベントのハンドルはどのスレッドから使ってもよい
unsafe impl Send for PipeIo {}

impl PipeIo {
    fn new(pipe: Arc<File>) -> Result<PipeIo> {
        let event = unsafe { CreateEventW(None, true, false, None) }?;
        Ok(PipeIo { pipe, event })
    }

    /// start で始めた読み書きが終わるまで待ち、進んだバイト数を返す
    fn wait(&self, start: impl FnOnce(HANDLE, *mut OVERLAPPED) -> windows::core::Result<()>) -> Result<usize> {
        let h = HANDLE(self.pipe.as_raw_handle() as *mut _);
        let mut ov = OVERLAPPED { hEvent: self.event, ..Default::default() };
        if let Err(e) = start(h, &mut ov) {
            if e.code() != ERROR_IO_PENDING.to_hresult() {
                return Err(e.into());
            }
        }
        let mut n = 0u32;
        unsafe { GetOverlappedResult(h, &ov, &mut n, true) }?;
        Ok(n as usize)
    }
}

impl Drop for PipeIo {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.event);
        }
    }
}

impl Read for PipeIo {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        match self.wait(|h, ov| unsafe { ReadFile(h, Some(buf), None, Some(ov)) }) {
            // 相手が閉じた
            Err(e) if e.raw_os_error() == Some(ERROR_BROKEN_PIPE.to_hresult().0) || e.kind() == ErrorKind::BrokenPipe => Ok(0),
            r => r,
        }
    }
}

impl Write for PipeIo {
    fn write(&mut self, buf: &[u8]) -> Result<usize> {
        self.wait(|h, ov| unsafe { WriteFile(h, Some(buf), None, Some(ov)) })
    }

    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rpc::{Msg, Rpc};
    use rmpv::Value;
    use std::process::{Child, Command, Stdio};

    #[test]
    fn tcp_addresses_are_told_from_pipes() {
        for a in ["127.0.0.1:6666", "localhost:80", "[::1]:6666", "my-host:1"] {
            assert!(is_tcp(a), "{a}");
        }
        for a in [r"\\.\pipe\nvim.1234.0", "//./pipe/nvim.1.0", r"C:\x\y", "C:/x:1", ":6666", "host", "host:", "host:99999"] {
            assert!(!is_tcp(a), "{a}");
        }
    }

    struct Server(Child);
    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn serve(addr: &str) -> Option<Server> {
        use std::os::windows::process::CommandExt;
        Command::new("nvim")
            .args(["--clean", "--headless", "--listen", addr])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .spawn()
            .ok()
            .map(Server)
    }

    fn connect_retry(addr: &str) -> Rpc {
        let t = Instant::now();
        loop {
            match Rpc::connect(addr) {
                Ok(r) => return r,
                Err(e) if t.elapsed() > Duration::from_secs(15) => panic!("{addr}: {e}"),
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        }
    }

    fn talk(rpc: &Rpc) {
        // 読み取りを待っている最中に書ける (固まらない)。大きなデータも往復できる
        std::thread::sleep(Duration::from_millis(200));
        let big = "あ".repeat(200_000);
        for text in ["x", big.as_str()] {
            let id = rpc.request("nvim_exec_lua", vec![Value::from("return ..."), Value::Array(vec![Value::from(text)])]);
            match rpc.rx.recv_timeout(Duration::from_secs(20)) {
                Ok(Msg::Response(i, Ok(v))) => assert!(i == id && v.as_str() == Some(text)),
                _ => panic!("応答がない"),
            }
        }
    }

    #[test]
    fn talks_to_a_running_nvim_over_a_pipe() {
        let addr = format!(r"\\.\pipe\wingnvim-link-test-{}", std::process::id());
        let Some(s) = serve(&addr) else {
            eprintln!("nvim がないので飛ばす");
            return;
        };
        let rpc = connect_retry(&addr);
        talk(&rpc);
        drop(s);
        // 相手が終わったら知らせが来る
        assert!(matches!(rpc.rx.recv_timeout(Duration::from_secs(10)), Ok(Msg::Exit)));
    }

    #[test]
    fn talks_to_a_running_nvim_over_tcp() {
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let addr = format!("127.0.0.1:{port}");
        let Some(_s) = serve(&addr) else {
            eprintln!("nvim がないので飛ばす");
            return;
        };
        talk(&connect_retry(&addr));
    }

    #[test]
    fn missing_pipe_is_an_error() {
        assert!(connect(r"\\.\pipe\wingnvim-no-such-pipe").is_err());
    }
}
