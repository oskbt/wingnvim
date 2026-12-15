//! 待機ウィンドウをメモリに留める。
//!
//! 待機ウィンドウは隠れたまま何分も何時間も使われない。そのあいだに Windows は、使われていない
//! プロセスのメモリ (ワーキングセット) を取り上げてページファイルへ書き出す。そうなると、呼び出された
//! ときにディスクから読み戻すことになり、「すぐ開く」はずの待機が遅くなる (HDD では数秒かかる)。
//! そこで、準備が終わった時点のワーキングセットを下限として固定し、取り上げられないようにする。
//! あわせて、裏のプロセスにかかる省電力の速度制限 (EcoQoS) の対象から外す。

use std::ffi::c_void;

type Handle = *mut c_void;

#[repr(C)]
#[derive(Default)]
struct ProcessMemoryCounters {
    cb: u32,
    page_fault_count: u32,
    peak_working_set_size: usize,
    working_set_size: usize,
    quota_peak_paged_pool_usage: usize,
    quota_paged_pool_usage: usize,
    quota_peak_non_paged_pool_usage: usize,
    quota_non_paged_pool_usage: usize,
    pagefile_usage: usize,
    peak_pagefile_usage: usize,
}

#[repr(C)]
struct PowerThrottlingState {
    version: u32,
    control_mask: u32,
    state_mask: u32,
}

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentProcess() -> Handle;
    fn GetLastError() -> u32;
    fn K32GetProcessMemoryInfo(process: Handle, counters: *mut ProcessMemoryCounters, cb: u32) -> i32;
    fn SetProcessWorkingSetSizeEx(process: Handle, min: usize, max: usize, flags: u32) -> i32;
    fn SetProcessInformation(process: Handle, class: i32, info: *const c_void, size: u32) -> i32;
    fn CreateFileW(name: *const u16, access: u32, share: u32, sec: *const c_void, disposition: u32, flags: u32, template: Handle) -> Handle;
    fn CreateFileMappingW(file: Handle, sec: *const c_void, protect: u32, size_high: u32, size_low: u32, name: *const u16) -> Handle;
    fn MapViewOfFile(mapping: Handle, access: u32, off_high: u32, off_low: u32, bytes: usize) -> *mut c_void;
    fn VirtualLock(addr: *const c_void, size: usize) -> i32;
    fn CloseHandle(h: Handle) -> i32;
    fn GetCurrentThread() -> Handle;
    fn SetThreadPriority(thread: Handle, priority: i32) -> i32;
}

const QUOTA_LIMITS_HARDWS_MIN_ENABLE: u32 = 0x1;
const QUOTA_LIMITS_HARDWS_MAX_DISABLE: u32 = 0x8;
const PROCESS_POWER_THROTTLING: i32 = 4;
const PROCESS_POWER_THROTTLING_EXECUTION_SPEED: u32 = 0x1;
const MB: usize = 1024 * 1024;

/// 自分のプロセス
pub fn current() -> Handle {
    unsafe { GetCurrentProcess() }
}

/// いまメモリに載っている量 (バイト)。取れなければ 0
pub fn working_set(process: Handle) -> usize {
    let mut c = ProcessMemoryCounters { cb: std::mem::size_of::<ProcessMemoryCounters>() as u32, ..Default::default() };
    if unsafe { K32GetProcessMemoryInfo(process, &mut c, c.cb) } == 0 {
        return 0;
    }
    c.working_set_size
}

/// 固定する下限。いま載っている量を MB 単位に切り上げ、8〜256 MB に収める
/// (異常に大きいときに、PC のメモリを抱え込みすぎないように)
pub fn pin_size(ws: usize) -> usize {
    (ws.div_ceil(MB) * MB).clamp(8 * MB, 256 * MB)
}

/// いま載っている分を下限として固定する。固定した量 (バイト)、失敗なら Windows のエラーコード
pub fn pin(process: Handle) -> Result<usize, u32> {
    let min = pin_size(working_set(process));
    // 上限は制限しない (HARDWS_MAX_DISABLE)。値は下限より大きければよい
    let ok = unsafe { SetProcessWorkingSetSizeEx(process, min, min * 4, QUOTA_LIMITS_HARDWS_MIN_ENABLE | QUOTA_LIMITS_HARDWS_MAX_DISABLE) };
    if ok == 0 {
        return Err(unsafe { GetLastError() });
    }
    Ok(min)
}

/// 裏のプロセスにかかる省電力の速度制限 (Windows 11 の EcoQoS) の対象から外す。
/// 古い Windows では失敗するが、もともと制限がないので無視してよい
pub fn no_throttle(process: Handle) {
    let s = PowerThrottlingState { version: 1, control_mask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED, state_mask: 0 };
    unsafe {
        SetProcessInformation(process, PROCESS_POWER_THROTTLING, &s as *const _ as *const c_void, std::mem::size_of::<PowerThrottlingState>() as u32);
    }
}

/// 今のスレッドを「裏の作業」扱いにする (CPU とディスクの優先度を下げる)。
/// キャッシュにないファイルを HDD から読むと 1〜2 分かかるので、使っている人の作業の邪魔をしないように
pub fn background_thread() {
    const THREAD_MODE_BACKGROUND_BEGIN: i32 = 0x0001_0000;
    unsafe {
        SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
    }
}

/// メモリに固定したファイルの集計
#[derive(Debug, Default, PartialEq)]
pub struct Pinned {
    pub files: usize,
    pub bytes: usize,
    /// 開けなかった・固定できなかったファイルの数
    pub failed: usize,
    /// 上限を超えたので固定しなかったファイルの数
    pub skipped: usize,
}

/// 固定するファイルの合計の上限、1 ファイルの上限
pub const PIN_BUDGET: usize = 64 * MB;
const PIN_FILE_MAX: usize = 4 * MB;

/// Neovim のランタイムのうち、ファイルを開くときに読まれうるもの (ヘルプ・チュートリアルは除く) を集める。
/// 返り値: (パス, サイズ)。どのファイルを開くときにも読まれるもの (直下のファイル・lua・plugin・autoload) が先、
/// ファイルの種類ごとのもの (syntax・ftplugin・indent など) が後。キャッシュにないと HDD では全部読むのに
/// 1〜2 分かかるので、大事なものから固定する。同じ組の中は名前順 (毎回同じ順になるように)
pub fn runtime_files(runtime: &std::path::Path) -> Vec<(std::path::PathBuf, usize)> {
    const SKIP_DIRS: [&str; 3] = ["doc", "tutor", "spell"];
    let mut out = Vec::new();
    let mut stack = vec![runtime.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            let name = e.file_name().to_string_lossy().to_lowercase();
            if ft.is_dir() {
                if !(dir == runtime && SKIP_DIRS.contains(&name.as_str())) {
                    stack.push(e.path());
                }
            } else if ft.is_file() && (name.ends_with(".vim") || name.ends_with(".lua") || name.ends_with(".scm")) {
                if let Ok(m) = e.metadata() {
                    out.push((e.path(), m.len() as usize));
                }
            }
        }
    }
    let core = |p: &std::path::Path| {
        let rel = p.strip_prefix(runtime).unwrap_or(p);
        let first = rel.components().next().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).unwrap_or_default();
        rel.components().count() == 1 || ["lua", "plugin", "autoload"].contains(&first.as_str())
    };
    out.sort_by_cached_key(|(p, _)| (!core(p), p.clone()));
    out
}

/// ファイルをメモリに対応づけて、物理メモリから外されないように固定する (プロセスが終わるまで)。
///
/// 固定したページは Windows のファイルキャッシュと同じ実体なので、nvim がそのファイルを読むときは
/// ディスクに行かない。待機ウィンドウが長く使われないあいだにキャッシュが捨てられて、
/// 呼び出されたときにディスクから読み直す (HDD で数秒) のを防ぐ。
///
/// 対応づけているあいだ、そのファイルは切り詰め・上書き保存ができなくなる。だから、ふだん書き換えない
/// Neovim のランタイムだけを渡すこと (ユーザーの設定やプラグインを渡してはいけない)。
pub fn pin_files(files: &[(std::path::PathBuf, usize)], budget: usize) -> Pinned {
    use std::os::windows::ffi::OsStrExt;
    const GENERIC_READ: u32 = 0x8000_0000;
    const SHARE_ALL: u32 = 0x7; // 読み・書き・削除を他に許す
    const OPEN_EXISTING: u32 = 3;
    const PAGE_READONLY: u32 = 0x02;
    const FILE_MAP_READ: u32 = 0x4;
    const INVALID: isize = -1;
    let mut p = Pinned::default();
    let mut chosen = Vec::new();
    for (path, size) in files {
        if *size == 0 {
            continue;
        }
        if *size > PIN_FILE_MAX || p.bytes + size > budget {
            p.skipped += 1;
            continue;
        }
        p.bytes += size;
        chosen.push((path, *size));
    }
    // VirtualLock できる量はワーキングセットの下限まで。固定する分だけ下限を上げておく
    let min = (working_set(current()) + p.bytes + 16 * MB).div_ceil(MB) * MB;
    unsafe {
        SetProcessWorkingSetSizeEx(current(), min, min * 4, QUOTA_LIMITS_HARDWS_MIN_ENABLE | QUOTA_LIMITS_HARDWS_MAX_DISABLE);
    }
    let mut locked = 0;
    for (path, size) in chosen {
        let w: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        // ビュー (対応づけ) はプロセスが終わるまで外さない。ファイルと対応づけのハンドルは閉じてよい
        let ok = unsafe {
            let f = CreateFileW(w.as_ptr(), GENERIC_READ, SHARE_ALL, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut());
            if f as isize == INVALID {
                false
            } else {
                let m = CreateFileMappingW(f, std::ptr::null(), PAGE_READONLY, 0, 0, std::ptr::null());
                CloseHandle(f);
                if m.is_null() {
                    false
                } else {
                    let v = MapViewOfFile(m, FILE_MAP_READ, 0, 0, 0);
                    CloseHandle(m);
                    !v.is_null() && VirtualLock(v, size) != 0
                }
            }
        };
        if ok {
            p.files += 1;
            locked += size;
        } else {
            p.failed += 1;
        }
    }
    p.bytes = locked;
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_files_skips_help_and_keeps_scripts() {
        let d = std::env::temp_dir().join(format!("wingnvim-keepwarm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for sub in ["syntax", "doc", "lua/vim", "doc2"] {
            std::fs::create_dir_all(d.join(sub)).unwrap();
        }
        for f in ["syntax/a.vim", "doc/help.txt", "doc/x.lua", "lua/vim/b.lua", "filetype.lua", "neovim.ico", "doc2/c.vim"] {
            std::fs::write(d.join(f), "0123456789").unwrap();
        }
        let got: Vec<String> = runtime_files(&d).into_iter().map(|(p, n)| format!("{}:{n}", p.strip_prefix(&d).unwrap().to_string_lossy().replace('\\', "/"))).collect();
        assert_eq!(got, ["filetype.lua:10", "lua/vim/b.lua:10", "doc2/c.vim:10", "syntax/a.vim:10"]);

        // 固定できる。上限を超える分は数に入れず、空のファイルは飛ばす
        std::fs::write(d.join("syntax/empty.vim"), "").unwrap();
        let files = runtime_files(&d);
        let p = pin_files(&files, 25);
        assert_eq!(p, Pinned { files: 2, bytes: 20, failed: 0, skipped: 2 });
        // 対応づけたままでも、ファイルの追記と削除はできる (共有を許して開いている)
        assert!(std::fs::OpenOptions::new().append(true).open(d.join("filetype.lua")).is_ok());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn pin_size_rounds_up_and_stays_in_range() {
        assert_eq!(pin_size(0), 8 * MB);
        assert_eq!(pin_size(50 * MB + 1), 51 * MB);
        assert_eq!(pin_size(50 * MB), 50 * MB);
        assert_eq!(pin_size(900 * MB), 256 * MB);
    }

    /// 自分のプロセスを固定でき、固定した量が今のワーキングセット以上になる
    #[test]
    fn pin_current_process() {
        let before = working_set(current());
        assert!(before > 0);
        let pinned = pin(current()).expect("SetProcessWorkingSetSizeEx");
        assert!(pinned >= before.min(256 * MB));
        no_throttle(current());
    }
}
