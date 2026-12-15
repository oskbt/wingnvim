//! 開いているファイルが外で書き換えられたかを、裏のスレッドで調べる。
//!
//! nvim は「フォーカスが戻った」と知らされると、開いている全バッファの更新確認をまとめて同期で行う。
//! 眠っているディスクや反応の遅い場所 (ネットワーク・クラウドのドライブ) のファイルが 1 つでもあると、
//! そのあいだ nvim 全体が止まる。そこで nvim にはその確認をさせず (FocusGained のイベントだけ起こす)、
//! こちらで調べて、変わっていたバッファだけ nvim に確認を頼む (nvimgui_checktime)。
//!
//! 比べる基準は、nvim がファイルを読み込んだ・保存した直後の更新時刻とサイズ (nvim 側の Lua が控えて送ってくる)。
//! 「変わった」と誤って判断しても害はない (nvim は自分の記録と比べ直すので、変わっていなければ何も起きない)。

use rmpv::Value;

/// ファイルの更新時刻 (UNIX 時刻の秒とナノ秒) とサイズ。ファイルがなければ None
pub type Stamp = Option<(i64, i64, i64)>;

#[derive(Debug, Clone, PartialEq)]
pub struct WatchFile {
    pub name: String,
    pub buf: i64,
    pub stamp: Stamp,
    /// いまどこかのウィンドウに表示されている (先に調べる)
    pub visible: bool,
}

/// nvim からの知らせ (nvimgui_files) を読む。1 件は { 名前, バッファ番号, 秒, ナノ秒, サイズ (なければ -1), 表示中 }
pub fn parse(list: &[Value]) -> Vec<WatchFile> {
    list.iter()
        .filter_map(|v| {
            let a = v.as_array()?;
            let size = a.get(4)?.as_i64()?;
            Some(WatchFile {
                name: a.first()?.as_str()?.to_string(),
                buf: a.get(1)?.as_i64()?,
                stamp: (size >= 0).then_some((a.get(2)?.as_i64()?, a.get(3)?.as_i64()?, size)),
                visible: a.get(5).and_then(|v| v.as_bool()).unwrap_or(false),
            })
        })
        .collect()
}

/// いまのファイルの状態
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Now {
    /// ある、またはない (消された)。置き場所には届いている
    Reachable(Stamp),
    /// 置き場所に届かない (ネットワークが切れた・ドライブが外れた・権限がないなど)。Windows のエラー番号つき
    Unreachable(i32),
}

/// 調べて分かったこと
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Found {
    /// 基準と違う (書き換えられた・消された・現れた): nvim に確認させる
    Changed,
    /// 置き場所に届かない: nvim には確認させない (nvim の確認は同期で、届かない場所を待つあいだ全体が止まる)
    Unreachable,
}

/// いまの更新時刻とサイズ (nvim 側の vim.uv.fs_stat と同じ値になる)
pub fn stat(path: &str) -> Now {
    const FILE_NOT_FOUND: i32 = 2;
    const PATH_NOT_FOUND: i32 = 3;
    match std::fs::metadata(path) {
        Ok(m) => Now::Reachable(m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| (d.as_secs() as i64, d.subsec_nanos() as i64, m.len() as i64))),
        Err(e) => match e.raw_os_error().unwrap_or(0) {
            // フォルダはあってファイルだけがない: 消された
            FILE_NOT_FOUND => Now::Reachable(None),
            // フォルダごとない: ドライブや共有の根元に届くなら「消された」、届かないなら「届かない」
            PATH_NOT_FOUND if root_exists(path) => Now::Reachable(None),
            code => Now::Unreachable(code),
        },
    }
}

/// パスの根元 (C:\ や \\server\share\) に届くか
fn root_exists(path: &str) -> bool {
    use std::path::{Component, Path};
    let mut root = std::path::PathBuf::new();
    for c in Path::new(path).components() {
        match c {
            Component::Prefix(_) | Component::RootDir => root.push(c),
            _ => break,
        }
    }
    !root.as_os_str().is_empty() && std::fs::metadata(&root).is_ok()
}

/// 調べる順: 表示中のファイルが先、表示していないバッファは後 (同じ組の中は元の順)
pub fn in_check_order(mut files: Vec<WatchFile>) -> Vec<WatchFile> {
    files.sort_by_key(|f| !f.visible);
    files
}

/// 順に調べ、基準と違っていた・届かなかったバッファを見つけるたびに found に渡す。返り値: (違っていた数, 届かなかった数)
pub fn scan(files: &[WatchFile], mut found: impl FnMut(i64, Found)) -> (usize, usize) {
    let (mut changed, mut unreachable) = (0, 0);
    for f in files {
        match stat(&f.name) {
            Now::Reachable(s) if s == f.stamp => {}
            Now::Reachable(_) => {
                found(f.buf, Found::Changed);
                changed += 1;
            }
            Now::Unreachable(_) => {
                found(f.buf, Found::Unreachable);
                unreachable += 1;
            }
        }
    }
    (changed, unreachable)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(path: &str) -> Stamp {
        match stat(path) {
            Now::Reachable(s) => s,
            Now::Unreachable(c) => panic!("unreachable {path}: {c}"),
        }
    }

    fn wf(name: &str, buf: i64, stamp: Stamp, visible: bool) -> WatchFile {
        WatchFile { name: name.to_string(), buf, stamp, visible }
    }

    #[test]
    fn parse_reads_entries_and_skips_broken_ones() {
        let e = |name: &str, buf: i64, s: i64, ns: i64, size: i64, vis: bool| {
            Value::Array(vec![Value::from(name), Value::from(buf), Value::from(s), Value::from(ns), Value::from(size), Value::from(vis)])
        };
        let list = vec![e("a", 3, 10, 20, 30, true), e("gone", 4, 0, 0, -1, false), Value::from("old format"), Value::Array(vec![Value::from("short")])];
        assert_eq!(parse(&list), [wf("a", 3, Some((10, 20, 30)), true), wf("gone", 4, None, false)]);
    }

    #[test]
    fn visible_files_are_checked_first() {
        let v = in_check_order(vec![wf("h1", 1, None, false), wf("v1", 2, None, true), wf("h2", 3, None, false), wf("v2", 4, None, true)]);
        assert_eq!(v.iter().map(|f| f.buf).collect::<Vec<_>>(), [2, 4, 1, 3]);
    }

    #[test]
    fn scan_reports_changed_deleted_and_appeared_files() {
        let d = std::env::temp_dir().join(format!("wingnvim-filecheck-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let p = |n: &str| d.join(n).to_string_lossy().into_owned();
        for n in ["same", "grown", "deleted"] {
            std::fs::write(p(n), "abc").unwrap();
        }
        let files = vec![
            wf(&p("same"), 1, st(&p("same")), true),
            wf(&p("grown"), 2, st(&p("grown")), true),
            wf(&p("deleted"), 3, st(&p("deleted")), false),
            wf(&p("appeared"), 4, None, false),
            wf(&p("never"), 5, None, false),
            // フォルダごと消された (ドライブには届く) → 「消された」。基準が「ない」なら何も起きない
            wf(&p("nodir/x"), 6, None, false),
            wf(&p("nodir/y"), 7, Some((1, 2, 3)), false),
            // 届かない場所 (存在しないサーバー・ドライブ)
            wf(r"\\wingnvim-no-such-host.invalid\share\a.txt", 8, Some((1, 2, 3)), false),
        ];
        assert!(files[0].stamp.is_some());
        std::fs::write(p("grown"), "abcdef").unwrap();
        std::fs::remove_file(p("deleted")).unwrap();
        std::fs::write(p("appeared"), "x").unwrap();
        let mut got = Vec::new();
        assert_eq!(scan(&files, |b, f| got.push((b, f))), (4, 1));
        assert_eq!(got, [(2, Found::Changed), (3, Found::Changed), (4, Found::Changed), (7, Found::Changed), (8, Found::Unreachable)]);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// nvim 側 (vim.uv.fs_stat) と同じ値になること。違うと、毎回すべてのファイルを「変わった」と判断してしまう
    #[test]
    fn stamp_matches_what_nvim_reports() {
        let d = std::env::temp_dir().join(format!("wingnvim-filecheck-nvim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("a.txt").to_string_lossy().replace('\\', "/");
        std::fs::write(&f, "hello\n").unwrap();
        let lua = format!(
            "{}\nvim.cmd('edit {f}')\nlocal l = nvimgui_report_files()\nio.stdout:write(string.format('STAMP=%d,%d,%d,%s\\n', l[1][3], l[1][4], l[1][5], tostring(l[1][6])))",
            crate::SETUP_LUA
        );
        let Some(out) = crate::keys::tests::run_nvim_lua(&lua) else {
            eprintln!("nvim がないので飛ばす");
            return;
        };
        let (s, ns, size) = st(&f).unwrap();
        assert!(out.contains(&format!("STAMP={s},{ns},{size},true")), "{out} / rust: {s},{ns},{size}");
        let _ = std::fs::remove_dir_all(&d);
    }
}
