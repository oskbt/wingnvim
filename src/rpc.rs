//! nvim との msgpack-rpc 通信。ふだんは自分で起動した nvim --embed の標準入出力、
//! :restart / :connect のあとは名前付きパイプか TCP で話す (link.rs)。
//! 読み取りスレッドが stdout を解析し、UI スレッドへ mpsc + PostMessage で渡す。

use rmpv::Value;
use std::io::{BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicIsize, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

pub enum Msg {
    Redraw(Vec<Value>),
    Notify(String, Vec<Value>),
    Response(u64, Result<Value, Value>),
    Exit,
}

pub struct Rpc {
    stdin: Mutex<Box<dyn Write + Send>>,
    pub rx: Receiver<Msg>,
    /// 自分で起動した nvim (繋ぎ直した相手なら None)
    child: Option<Child>,
    /// nvim のプロセス id (TCP で繋いだ相手は分からない)
    pid: Option<u32>,
    /// nvim の標準エラー出力 (起動失敗時の表示用)
    pub stderr: Arc<Mutex<String>>,
}

/// リクエストの通し番号。繋ぎ直しても続きから振る (前の nvim への依頼と取り違えないように)
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

impl Rpc {
    /// nvim のプロセスのハンドル (メモリの固定などに使う)。繋ぎ直した相手なら null
    pub fn process_handle(&self) -> *mut std::ffi::c_void {
        use std::os::windows::io::AsRawHandle;
        self.child.as_ref().map(|c| c.as_raw_handle() as *mut _).unwrap_or(std::ptr::null_mut())
    }

    /// 動いている nvim に繋ぐ (addr は名前付きパイプか host:port)。繋がるまで待つので UI スレッドでは呼ばない
    pub fn connect(addr: &str) -> std::io::Result<Rpc> {
        let c = crate::link::connect(addr)?;
        let (tx, rx) = channel();
        let r = c.reader;
        std::thread::spawn(move || reader(r, tx));
        Ok(Rpc { stdin: Mutex::new(c.writer), rx, child: None, pid: c.pid, stderr: Default::default() })
    }
}

pub static WAKE_HWND: AtomicIsize = AtomicIsize::new(0);
pub const WM_RPC: u32 = 0x8000 + 1; // WM_APP + 1

fn wake() {
    let h = WAKE_HWND.load(Ordering::Relaxed);
    if h != 0 {
        unsafe {
            use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
            let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                HWND(h as *mut _),
                WM_RPC,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

impl Rpc {
    pub fn spawn(nvim: &str, args: &[String]) -> std::io::Result<Arc<Rpc>> {
        use std::os::windows::process::CommandExt;
        let mut cmd = Command::new(nvim);
        cmd.arg("--embed")
            .arg("--cmd")
            .arg("let g:nvimgui = 1")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        let mut child = cmd.spawn()?;
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let (tx, rx) = channel();
        let err_buf = Arc::new(Mutex::new(String::new()));
        let rpc = Arc::new(Rpc {
            stdin: Mutex::new(Box::new(stdin)),
            rx,
            pid: Some(child.id()),
            child: Some(child),
            stderr: err_buf.clone(),
        });
        std::thread::spawn(move || reader(stdout, tx));
        std::thread::spawn(move || {
            let mut r = stderr;
            let mut buf = Vec::new();
            let _ = r.read_to_end(&mut buf);
            if let Ok(mut e) = err_buf.lock() {
                e.push_str(&String::from_utf8_lossy(&buf));
            }
        });
        Ok(rpc)
    }

    /// nvim を子プロセス (LSP サーバーなど) ごと止める
    pub fn kill_tree(&self) {
        use std::os::windows::process::CommandExt;
        let Some(pid) = self.pid else { return };
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &pid.to_string()])
            .creation_flags(0x0800_0000)
            .output();
    }

    fn send(&self, v: Value) {
        let mut buf = Vec::new();
        let _ = rmpv::encode::write_value(&mut buf, &v);
        if let Ok(mut s) = self.stdin.lock() {
            let _ = s.write_all(&buf);
            let _ = s.flush();
        }
    }

    /// 応答は Msg::Response で返る (id を返す)。
    pub fn request(&self, method: &str, params: Vec<Value>) -> u64 {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        self.send(Value::Array(vec![
            Value::from(0),
            Value::from(id),
            Value::from(method),
            Value::Array(params),
        ]));
        id
    }

    pub fn notify(&self, method: &str, params: Vec<Value>) {
        self.send(Value::Array(vec![
            Value::from(2),
            Value::from(method),
            Value::Array(params),
        ]));
    }

    pub fn input(&self, keys: &str) {
        crate::log(&format!("input {keys:?}"));
        self.notify("nvim_input", vec![Value::from(keys)]);
    }

    pub fn input_mouse(&self, button: &str, action: &str, modifier: &str, row: i64, col: i64) {
        self.notify(
            "nvim_input_mouse",
            vec![
                Value::from(button),
                Value::from(action),
                Value::from(modifier),
                Value::from(0),
                Value::from(row),
                Value::from(col),
            ],
        );
    }

    pub fn try_resize(&self, cols: i64, rows: i64) {
        self.notify("nvim_ui_try_resize", vec![Value::from(cols), Value::from(rows)]);
    }
}

fn reader(stdout: impl Read, tx: Sender<Msg>) {
    let mut r = BufReader::new(stdout);
    loop {
        let v = match rmpv::decode::read_value(&mut r) {
            Ok(v) => v,
            Err(_) => break,
        };
        let arr = match v {
            Value::Array(a) => a,
            _ => continue,
        };
        if arr.is_empty() {
            continue;
        }
        match arr[0].as_i64() {
            Some(1) if arr.len() == 4 => {
                let id = arr[1].as_u64().unwrap_or(0);
                let res = if arr[2].is_nil() {
                    Ok(arr[3].clone())
                } else {
                    Err(arr[2].clone())
                };
                let _ = tx.send(Msg::Response(id, res));
            }
            Some(2) if arr.len() == 3 => {
                let name = arr[1].as_str().unwrap_or("").to_string();
                let params = match &arr[2] {
                    Value::Array(p) => p.clone(),
                    _ => vec![],
                };
                if name == "redraw" {
                    let _ = tx.send(Msg::Redraw(params));
                } else {
                    let _ = tx.send(Msg::Notify(name, params));
                }
            }
            _ => {}
        }
        wake();
    }
    let _ = tx.send(Msg::Exit);
    wake();
}

/// 値を map として引く補助
pub fn map_get<'a>(m: &'a [(Value, Value)], key: &str) -> Option<&'a Value> {
    m.iter().find(|(k, _)| k.as_str() == Some(key)).map(|(_, v)| v)
}
