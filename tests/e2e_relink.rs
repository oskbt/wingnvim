//! :restart / :connect で、窓を開いたまま別の nvim に繋ぎ替わることを確かめる E2E テスト。
//! 画面に窓が出るので `cargo test --release -- --ignored` で実行する (マウスは使わないので並列でよい)。

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::*;

mod common;

const EXE: &str = env!("CARGO_BIN_EXE_wingnvim");

fn wait_until<T>(what: &str, secs: u64, mut f: impl FnMut() -> Option<T>) -> T {
    let t = Instant::now();
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(t.elapsed() < Duration::from_secs(secs), "待ちきれない: {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn expr(pipe: &str, e: &str) -> Option<String> {
    let out = Command::new("nvim").args(["--clean", "--headless", "--server", pipe, "--remote-expr", e]).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// 途中で失敗しても残さない (子の nvim ごと止める)
struct Proc(Child);
impl Proc {
    fn exited(&mut self) -> bool {
        matches!(self.0.try_wait(), Ok(Some(_)))
    }
}
impl Drop for Proc {
    fn drop(&mut self) {
        if !self.exited() {
            let _ = Command::new("taskkill").args(["/T", "/F", "/PID", &self.0.id().to_string()]).output();
            let _ = self.0.wait();
        }
    }
}

struct Gui {
    proc: Proc,
    pipe: String,
    hwnd: HWND,
    dir: PathBuf,
}

impl Gui {
    fn launch(tag: &str, args: &[&str]) -> Gui {
        let dir = std::env::temp_dir().join(format!("nvimgui-e2e-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), "hello").unwrap();
        std::fs::write(dir.join("config.ini"), "").unwrap();
        let pipe = format!(r"\\.\pipe\nvimgui-e2e-{tag}-{}", std::process::id());
        let child = Command::new(EXE)
            .env("NVIMGUI_INSTANCE", common::instance())
            .env("NVIMGUI_STATE_FILE", dir.join("state.json"))
            .env("NVIMGUI_CONFIG", dir.join("config.ini"))
            // 本物の自動開始の登録 (タスク wingnvim) を消さないよう、別の名前にする
            .env("NVIMGUI_RUN_VALUE", "wingnvim-e2e-test")
            .env("NVIMGUI_LOG", dir.join("log.txt"))
            .current_dir(&dir)
            .args(["--new-window", "--clean", "--listen", &pipe])
            .args(args)
            .spawn()
            .expect("起動");
        let proc = Proc(child);
        let pid = proc.0.id();
        let hwnd = wait_until("窓", 15, || {
            common::my_windows().into_iter().find(|&h| {
                let mut p = 0u32;
                unsafe { GetWindowThreadProcessId(h, Some(&mut p)) };
                p == pid
            })
        });
        let g = Gui { proc, pipe, hwnd, dir };
        wait_until("nvim", 15, || expr(&g.pipe, "len(nvim_list_uis())").filter(|s| s == "1"));
        g
    }

    /// 窓に文字を打つ (:connect は「最後に入力した画面」を繋ぎ替えるので、窓から打つ必要がある)
    fn type_line(&self, s: &str) {
        for c in s.encode_utf16().chain([13]) {
            unsafe { PostMessageW(self.hwnd, WM_CHAR, WPARAM(c as usize), LPARAM(0)).unwrap() };
        }
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.join("log.txt")).unwrap_or_default()
    }

    /// 繋ぎ替えが n 回済み、窓が読み込みを終えた
    fn wait_relinked(&mut self, n: usize) {
        let t = Instant::now();
        while self.log().matches("relink: connected").count() < n || self.log().matches("nvim ready").count() < n + 1 {
            assert!(!self.proc.exited(), "窓が閉じた:\n{}", self.log());
            assert!(t.elapsed() < Duration::from_secs(20), "繋ぎ替わらない:\n{}", self.log());
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn close(&self) {
        unsafe { PostMessageW(self.hwnd, WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap() };
    }
}

/// 見えているターミナル・コンソールの窓
fn console_windows() -> Vec<isize> {
    unsafe extern "system" fn each(h: HWND, p: LPARAM) -> BOOL {
        let mut b = [0u16; 64];
        let n = GetClassNameW(h, &mut b) as usize;
        let class = String::from_utf16_lossy(&b[..n]);
        if IsWindowVisible(h).as_bool() && (class == "CASCADIA_HOSTING_WINDOW_CLASS" || class == "ConsoleWindowClass") {
            (*(p.0 as *mut Vec<isize>)).push(h.0 as isize);
        }
        TRUE
    }
    let mut v: Vec<isize> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut v as *mut _ as isize));
    }
    v
}

fn serve(tag: &str) -> (Proc, String) {
    let pipe = format!(r"\\.\pipe\nvimgui-e2e-{tag}-{}", std::process::id());
    let c = Command::new("nvim")
        .args(["--clean", "--headless", "--listen", &pipe])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_until("サーバー", 15, || expr(&pipe, "1").filter(|s| s == "1"));
    (Proc(c), pipe)
}

#[test]
#[ignore]
fn e2e_restart_keeps_the_window() {
    let consoles = console_windows();
    let mut g = Gui::launch("restart", &["a.txt"]);
    let old = expr(&g.pipe, "getpid()").unwrap();
    // 2 回続けて (2 回目は、繋ぎ直した接続からの再起動)
    let mut last = old;
    for n in 1..=2 {
        g.type_line(":restart");
        g.wait_relinked(n);
        // --listen のアドレスは新しい nvim が引き継ぐ
        let new = wait_until("新しい nvim", 20, || expr(&g.pipe, "getpid()").filter(|p| *p != last));
        assert_eq!(expr(&g.pipe, "len(nvim_list_uis())").as_deref(), Some("1"));
        assert_eq!(expr(&g.pipe, "exists('g:nvimgui')").as_deref(), Some("1"));
        last = new;
    }
    // 再起動した nvim のコンソールが窓として残らず、外部コマンドと端末も使える
    wait_until("コンソールの窓が消える", 10, || console_windows().iter().all(|h| consoles.contains(h)).then_some(()));
    assert_eq!(expr(&g.pipe, "trim(system(['cmd', '/c', 'echo sys-ok']))").as_deref(), Some("sys-ok"));
    expr(&g.pipe, r#"luaeval("vim.api.nvim_buf_call(vim.api.nvim_create_buf(false, true), function() vim.fn.jobstart({ 'cmd', '/c', 'echo term-ok' }, { term = true }) vim.g.tb = vim.api.nvim_get_current_buf() end)")"#);
    wait_until(":terminal", 10, || expr(&g.pipe, "join(getbufline(g:tb, 1, '$'))").filter(|s| s.contains("term-ok")));
    assert!(console_windows().iter().all(|h| consoles.contains(h)));
    // 打った文字が新しい nvim に届き、スクロールバー用の知らせも来る
    let before = g.log().matches("notify nvimgui_wins").count();
    g.type_line(":let g:typed = 1");
    g.type_line(":call setline(1, range(50))");
    wait_until("入力", 10, || expr(&g.pipe, "get(g:, 'typed')").filter(|s| s == "1"));
    wait_until("nvimgui_wins", 10, || (g.log().matches("notify nvimgui_wins").count() > before).then_some(()));
    // 閉じれば、起動し直した nvim も残らない
    g.type_line(":set nomodified");
    wait_until("nomodified", 10, || expr(&g.pipe, "&modified").filter(|s| s == "0"));
    g.close();
    wait_until("窓の終了", 15, || g.proc.exited().then_some(()));
    wait_until("nvim の終了", 15, || expr(&g.pipe, "1").is_none().then_some(()));
}

#[test]
#[ignore]
fn e2e_refused_restart_leaves_everything_as_is() {
    // 未保存で :restart が取りやめになったら、そのまま使い続けられ、あとで普通に閉じられる
    let mut g = Gui::launch("refused", &["a.txt"]);
    let pid = expr(&g.pipe, "getpid()").unwrap();
    g.type_line(":call setline(1, 'changed')");
    g.type_line(":restart");
    wait_until("restart の指示", 20, || g.log().contains("restart: next is").then_some(()));
    std::thread::sleep(Duration::from_secs(2));
    assert!(!g.proc.exited());
    // Press ENTER が出ていれば抜ける
    g.type_line("");
    assert_eq!(wait_until("元の nvim", 15, || expr(&g.pipe, "getpid()")), pid);
    assert_eq!(expr(&g.pipe, "getline(1)").as_deref(), Some("changed"));
    g.type_line(":qa!");
    // 失敗の知らせ (ダイアログ) が出ても閉じられること
    wait_until("窓の終了", 20, || {
        if let Some(d) = common::owned_dialog(g.hwnd) {
            unsafe {
                let _ = PostMessageW(d, WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        g.proc.exited().then_some(())
    });
}

#[test]
#[ignore]
fn e2e_connect_switches_and_closing_leaves_the_server() {
    let (mut server, addr) = serve("server");
    let mut a = Gui::launch("connA", &[]);
    let mut b = Gui::launch("connB", &[]);
    // 元の nvim は、0.13 からは :connect が終わらせる。0.12 では残るので自分で終わらせる
    let old_ends = expr(&addr, "has('nvim-0.13')").as_deref() == Some("1");
    a.type_line(&format!(":connect {addr}"));
    a.wait_relinked(1);
    b.type_line(&format!(":connect {addr}"));
    b.wait_relinked(1);
    assert_eq!(expr(&addr, "len(nvim_list_uis())").as_deref(), Some("2"));
    if !old_ends {
        expr(&a.pipe, "execute('qa!')");
        expr(&b.pipe, "execute('qa!')");
    }
    wait_until("元の nvim の終了", 15, || expr(&a.pipe, "1").is_none().then_some(()));
    // 片方の窓から打つと、両方の窓に知らせが届く
    let count = |g: &Gui| g.log().matches("notify nvimgui_wins").count();
    let (na, nb) = (count(&a), count(&b));
    a.type_line(":call setline(1, range(50))");
    wait_until("入力", 10, || expr(&addr, "line('$')").filter(|s| s == "50"));
    wait_until("両方に届く", 10, || (count(&a) > na && count(&b) > nb).then_some(()));
    // 窓を閉じても、相手の nvim (と未保存の中身) は残る
    a.close();
    wait_until("A の終了", 15, || a.proc.exited().then_some(()));
    b.close();
    wait_until("B の終了", 15, || b.proc.exited().then_some(()));
    wait_until("画面なし", 10, || expr(&addr, "len(nvim_list_uis())").filter(|s| s == "0"));
    assert_eq!(expr(&addr, "line('$')").as_deref(), Some("50"));
    assert!(!server.exited());
}
