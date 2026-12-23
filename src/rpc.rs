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

/// nvim への書き込み口。UI スレッドと、依頼に返事をする読み取りスレッドが使う
type Writer = Arc<Mutex<Box<dyn Write + Send>>>;

pub struct Rpc {
    stdin: Writer,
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
        let stdin: Writer = Arc::new(Mutex::new(c.writer));
        let w = stdin.clone();
        std::thread::spawn(move || reader(r, tx, w));
        Ok(Rpc { stdin, rx, child: None, pid: c.pid, stderr: Default::default() })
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
        let stdin: Writer = Arc::new(Mutex::new(Box::new(stdin)));
        let w = stdin.clone();
        let err_buf = Arc::new(Mutex::new(String::new()));
        let rpc = Arc::new(Rpc {
            stdin,
            rx,
            pid: Some(child.id()),
            child: Some(child),
            stderr: err_buf.clone(),
        });
        std::thread::spawn(move || reader(stdout, tx, w));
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
        write(&self.stdin, &v);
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

fn write(to: &Writer, v: &Value) {
    let mut buf = Vec::new();
    let _ = rmpv::encode::write_value(&mut buf, v);
    if let Ok(mut s) = to.lock() {
        let _ = s.write_all(&buf);
        let _ = s.flush();
    }
}

/// nvim からの依頼への返事。nvimgui_sync は「ここまで届いた」と返すだけ (SETUP_LUA)
fn reply(id: &Value, method: &str) -> Value {
    let (err, result) = match method {
        "nvimgui_sync" => (Value::Nil, Value::Nil),
        // クリップボードのない nvim (SSH で繋いだ先など) が、"+ の中身を尋ねてきた
        "nvimgui_clipboard_get" => (Value::Nil, pending_reply().unwrap_or_else(|| clipboard_reply(clipboard_text()))),
        _ => (Value::from(format!("unknown method: {method}")), Value::Nil),
    };
    Value::Array(vec![Value::from(1), id.clone(), err, result])
}

/// この窓が nvim に頼まれてクリップボードへ入れた文字と、その種類 (v・V・ブロック)。
/// クリップボードがそのままなら、貼り付けのときに同じ種類を返す
pub static LAST_COPY: Mutex<Option<(String, String)>> = Mutex::new(None);

/// nvim が "+ へ入れたが、まだ窓がクリップボードへ書いていない文字と種類。
/// 書くのは窓のスレッドなので、書く前に nvim が読みに来たら (コピーしてすぐ貼り付けるマクロなど)、これを返す
pub static PENDING_COPY: Mutex<Option<(String, String)>> = Mutex::new(None);

/// nvimgui_clipboard_set の引数から、クリップボードへ入れる文字 (改行は \n) と種類を取り出す
pub fn copy_args(args: &[Value]) -> (String, String) {
    let lines: Vec<&str> = args.first().and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|v| v.as_str()).collect()).unwrap_or_default();
    // 行単位のときは、nvim が最後に空の行を付けてくる (つなぐと、末尾が改行になる)
    (lines.join("\n"), args.get(1).and_then(|v| v.as_str()).unwrap_or("").to_string())
}

/// まだクリップボードへ書いていないコピーがあれば、それを返事にする
fn pending_reply() -> Option<Value> {
    let (text, kind) = PENDING_COPY.lock().ok()?.clone()?;
    Some(Value::Array(vec![Value::Array(text.split('\n').map(Value::from).collect()), Value::from(kind)]))
}

/// nvim のクリップボードの読み取りへの返事: [行の並び, 種類]。種類が分からなければ空で、nvim が決める
fn clipboard_reply(text: Option<String>) -> Value {
    let text = text.unwrap_or_default().replace("\r\n", "\n");
    let kind = LAST_COPY.lock().ok().and_then(|l| l.as_ref().filter(|(t, _)| *t == text).map(|(_, k)| k.clone())).unwrap_or_default();
    Value::Array(vec![Value::Array(text.split('\n').map(Value::from).collect()), Value::from(kind)])
}

/// クリップボードの文字 (CF_UNICODETEXT)
fn clipboard_text() -> Option<String> {
    use windows::Win32::Foundation::HGLOBAL;
    use windows::Win32::System::DataExchange::*;
    use windows::Win32::System::Memory::*;
    use windows::Win32::System::Ole::CF_UNICODETEXT;
    unsafe {
        // ほかのアプリが開いている最中なら、少し待ってやり直す
        let mut opened = false;
        for _ in 0..10 {
            if OpenClipboard(None).is_ok() {
                opened = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        if !opened {
            return None;
        }
        let text = GetClipboardData(CF_UNICODETEXT.0 as u32).ok().and_then(|h| {
            let g = HGLOBAL(h.0);
            let p = GlobalLock(g) as *const u16;
            if p.is_null() {
                return None;
            }
            let max = GlobalSize(g) / 2;
            let n = (0..max).take_while(|i| *p.add(*i) != 0).count();
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
            let _ = GlobalUnlock(g);
            Some(s)
        });
        let _ = CloseClipboard();
        text
    }
}

fn reader(stdout: impl Read, tx: Sender<Msg>, stdin: Writer) {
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
            // UI スレッドがふさがっていても nvim を待たせないよう、ここで返事をする
            Some(0) if arr.len() == 4 => {
                write(&stdin, &reply(&arr[1], arr[2].as_str().unwrap_or("")));
                continue;
            }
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
                if name == "nvimgui_clipboard_set" {
                    // 届いた順を保つため、読み取りのスレッドで先に覚えておく (すぐあとの読み取りに、これを返す)
                    if let Ok(mut p) = PENDING_COPY.lock() {
                        *p = Some(copy_args(&params));
                    }
                }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// 読み取りスレッドが nvim の依頼に返事をする (返事がないと、離れるときに nvim が止まる)
    #[test]
    fn answers_requests_from_nvim() {
        let args: Vec<String> = ["--clean", "-n", "--headless"].map(String::from).to_vec();
        let rpc = Rpc::spawn("nvim", &args).unwrap();
        let lua = "local c = vim.api.nvim_list_chans()[1].id
            local ok = pcall(vim.rpcrequest, c, 'nvimgui_sync')
            local other = pcall(vim.rpcrequest, c, 'no_such_method')
            return { ok, other }";
        let id = rpc.request("nvim_exec_lua", vec![Value::from(lua), Value::Array(vec![])]);
        let got = loop {
            match rpc.rx.recv_timeout(std::time::Duration::from_secs(20)).expect("返事が来ない") {
                Msg::Response(i, r) if i == id => break r,
                Msg::Exit => panic!("nvim が終わった"),
                _ => {}
            }
        };
        rpc.notify("nvim_command", vec![Value::from("qa!")]);
        assert_eq!(got, Ok(Value::Array(vec![Value::from(true), Value::from(false)])));
    }

    /// "+ へコピーしてすぐ読むと、窓がクリップボードへ書く前でも、いまコピーしたものが返る
    #[test]
    fn paste_right_after_copy_returns_what_was_copied() {
        let args: Vec<String> = ["--clean", "-n", "--headless"].map(String::from).to_vec();
        let rpc = Rpc::spawn("nvim", &args).unwrap();
        let lua = "local c = vim.api.nvim_list_chans()[1].id
            vim.rpcnotify(c, 'nvimgui_clipboard_set', { 'copied just now', '' }, 'V')
            local _, r = pcall(vim.rpcrequest, c, 'nvimgui_clipboard_get')
            return r";
        let id = rpc.request("nvim_exec_lua", vec![Value::from(lua), Value::Array(vec![])]);
        let got = loop {
            match rpc.rx.recv_timeout(std::time::Duration::from_secs(20)).expect("返事が来ない") {
                Msg::Response(i, r) if i == id => break r,
                Msg::Exit => panic!("nvim が終わった"),
                _ => {}
            }
        };
        rpc.notify("nvim_command", vec![Value::from("qa!")]);
        *PENDING_COPY.lock().unwrap() = None;
        assert_eq!(got, Ok(Value::Array(vec![Value::Array(vec![Value::from("copied just now"), Value::from("")]), Value::from("V")])));
    }

    /// GUI が読むのを遅れていても、:connect の知らせは届く (0.13 は送った直後に終了処理へ進み、書きかけを捨てる)
    #[test]
    fn connect_is_told_even_if_the_reader_is_late() {
        use std::os::windows::process::CommandExt;
        use std::time::Duration;
        let pipe = format!(r"\\.\pipe\nvimgui-late-{}", std::process::id());
        let nvim = |args: &[&str]| {
            let mut c = Command::new("nvim");
            c.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(0x0800_0000);
            c.spawn().unwrap()
        };
        struct Kill(Child);
        impl Drop for Kill {
            fn drop(&mut self) {
                let _ = self.0.kill();
            }
        }
        let _server = Kill(nvim(&["--clean", "--headless", "--listen", &pipe]));
        let mut c = Kill(nvim(&["--embed", "--clean", "-n"]));
        let out = c.0.stdout.take().unwrap();
        let (tx, rx) = channel();
        let to: Writer = Arc::new(Mutex::new(Box::new(c.0.stdin.take().unwrap())));
        let rpc = Rpc { stdin: to.clone(), rx, child: None, pid: None, stderr: Default::default() };
        let map = || Value::Map(vec![]);
        rpc.notify("nvim_set_client_info", vec!["wingnvim".into(), map(), "ui".into(), map(), map()]);
        rpc.notify("nvim_exec_lua", vec![crate::LEAVE_LUA.into(), Value::Array(vec![])]);
        let opts = Value::Map(vec![("rgb".into(), true.into()), ("ext_linegrid".into(), true.into())]);
        rpc.request("nvim_ui_attach", vec![120.into(), 40.into(), opts]);
        // パイプに入りきらない量を描かせてから :connect する
        let fill = "for i = 1, 60 do
              local l = {}
              for k = 1, 60 do l[k] = vim.fn.sha256(k .. '-' .. i):rep(2) end
              vim.api.nvim_buf_set_lines(0, 0, -1, false, l)
              vim.cmd.redraw()
            end
            vim.bo.modified = false";
        rpc.notify("nvim_exec_lua", vec![fill.into(), Value::Array(vec![])]);
        std::thread::sleep(Duration::from_millis(1500));
        rpc.input(&format!(":connect {}<CR>", pipe));
        std::thread::sleep(Duration::from_millis(1500));
        std::thread::spawn(move || reader(out, tx, to));
        let mut told = false;
        loop {
            match rpc.rx.recv_timeout(Duration::from_secs(20)).expect("nvim が離れない") {
                Msg::Redraw(ev) => told |= ev.iter().any(|e| e.as_array().is_some_and(|a| a[0].as_str() == Some("connect"))),
                Msg::Exit => break,
                _ => {}
            }
        }
        // 0.12 では元の nvim が残る。0.13 では自分で終わるのを待つ (途中で止めるとターミナルの窓が残る)
        for _ in 0..60 {
            if c.0.try_wait().is_ok_and(|s| s.is_some()) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(told, "繋ぎ先の知らせが届いていない");
    }
}
