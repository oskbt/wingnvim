//! Windows のショートカット ([keyboard] windows_shortcuts = true)。
//! 割り当ては Vim script のファイル (wingnvim-keys.vim) に置き、nvim の設定より先に読み込ませる。
//! ユーザーがそのファイルを書き換えられ、init.vim (_vimrc) に書いた割り当てが勝つようにするため。

use std::path::{Path, PathBuf};

pub const FILE_NAME: &str = "wingnvim-keys.vim";
/// 既定の内容 (assets/wingnvim-keys.vim)
pub const DEFAULT_KEYS: &str = include_str!("../assets/wingnvim-keys.vim");

/// 置き場所: 設定ファイル (wingnvim.ini) と同じフォルダ
pub fn path() -> PathBuf {
    crate::config::path().with_file_name(FILE_NAME)
}

/// なければ既定の内容で作る (改行は CRLF: メモ帳で開くため)。読めるファイルがあれば true
pub fn ensure(p: &Path) -> bool {
    if p.is_file() {
        return true;
    }
    std::fs::write(p, DEFAULT_KEYS.replace("\r\n", "\n").replace('\n', "\r\n")).is_ok()
}

/// nvim に渡す引数: 設定より先に (--cmd) そのファイルを読み込む
pub fn nvim_args(p: &Path) -> Vec<String> {
    let f = p.to_string_lossy().replace('\'', "''");
    vec!["--cmd".to_string(), format!("execute 'source' fnameescape('{f}')")]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lua_tests::lua_test;

    #[test]
    fn args_quote_the_path() {
        let a = nvim_args(Path::new(r"C:\Users\o'neil\wingnvim-keys.vim"));
        assert_eq!(a, vec!["--cmd", r"execute 'source' fnameescape('C:\Users\o''neil\wingnvim-keys.vim')"]);
    }

    #[test]
    fn ensure_creates_once_and_keeps_edits() {
        let dir = std::env::temp_dir().join(format!("wingnvim-keys-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(FILE_NAME);
        let _ = std::fs::remove_file(&p);
        assert!(ensure(&p));
        assert!(std::fs::read_to_string(&p).unwrap().contains("vnoremap <C-C> \"+y\r\n"));
        std::fs::write(&p, "\" mine\n").unwrap();
        assert!(ensure(&p));
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "\" mine\n", "書き換えたファイルは上書きしない");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 同梱のファイルを読み込んだ nvim で body を実行する。クリップボードは本物に触らない入れ物に差し替える
    fn with_keys(body: &str) {
        let file = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/wingnvim-keys.vim").replace('\\', "/");
        let pre = format!(
            r#"
vim.cmd([[
let g:tc = ['']
let g:clipboard = {{'name': 't', 'cache_enabled': 0,
  \ 'copy': {{'+': {{l, t -> extend(g:, {{'tc': l}})}}, '*': {{l, t -> extend(g:, {{'tc': l}})}}}},
  \ 'paste': {{'+': {{-> g:tc}}, '*': {{-> g:tc}}}}}}
]])
vim.cmd.source('{file}')
function keys(s) vim.api.nvim_feedkeys(vim.api.nvim_replace_termcodes(s, true, false, true), 'tx', false) end
function buf(lines) reset() vim.api.nvim_buf_set_lines(0, 0, -1, false, lines) vim.cmd('normal! gg0') end
function lines() return vim.api.nvim_buf_get_lines(0, 0, -1, false) end
function clip(s) vim.fn.setreg('+', s) end
"#
        );
        lua_test(&format!("{pre}\n{body}"));
    }

    #[test]
    fn copy_cut_paste() {
        with_keys(
            r#"
buf({ 'hello world' })
keys('viw<C-C>')
eq('Ctrl+C copies the selection', vim.fn.getreg('+'), 'hello')
eq('Ctrl+C leaves the text', lines(), { 'hello world' })

keys('viw<C-X>')
eq('Ctrl+X cuts', { vim.fn.getreg('+'), lines()[1] }, { 'hello', ' world' })

clip('abc')
buf({ 'xyz' })
keys('<C-V>')
eq('Ctrl+V pastes in normal mode', lines(), { 'abcxyz' })

buf({ 'xyz' })
keys('A-<C-V>-')
eq('Ctrl+V pastes in insert mode and typing continues', lines(), { 'xyz-abc-' })

buf({ 'one two' })
keys('viw<C-V>')
eq('Ctrl+V replaces the selection', lines(), { 'abc two' })
eq('replacing does not change the clipboard', vim.fn.getreg('+'), 'abc')

buf({ 'one two' })
keys('<S-Insert>')
eq('Shift+Insert pastes too', lines(), { 'abcone two' })
"#,
        );
    }

    #[test]
    fn paste_in_command_line_is_literal() {
        with_keys(
            r#"
clip('a b')
keys(':let g:got = "<C-V>"<CR>')
eq('Ctrl+V pastes in the command line', vim.g.got, 'a b')
clip('x\rlet g:bad = 1')
keys(':let g:got2 = 1 "<C-V><CR>')
eq('a pasted line break does not run a second command', vim.g.bad, nil)
"#,
        );
    }

    #[test]
    fn undo_redo_select_all_save() {
        with_keys(
            r#"
buf({ 'a' })
keys('ib<Esc>')
keys('<C-Z>')
eq('Ctrl+Z undoes', lines(), { 'a' })
keys('<C-Y>')
eq('Ctrl+Y redoes', lines(), { 'ba' })

buf({ 'l1', 'l2', 'l3' })
keys('<C-A><C-C>')
eq('Ctrl+A then Ctrl+C copies everything', vim.fn.getreg('+'), 'l1\nl2\nl3\n')

buf({ 'l1', 'l2' })
keys('<C-A>X')
eq('typing over select-all replaces the text', lines(), { 'X' })

local f = path('s.txt')
vim.cmd('edit ' .. vim.fn.fnameescape(f))
keys('isaved<C-S>')
eq('Ctrl+S saves from insert mode', vim.fn.readfile(f), { 'saved' })
"#,
        );
    }

    #[test]
    fn shift_arrows_select_and_user_mappings_win() {
        with_keys(
            r#"
buf({ 'abcdef' })
keys('<S-Right><S-Right><C-C>')
eq('Shift+Right selects and Ctrl+C copies it', vim.fn.getreg('+'), 'ab')

-- あとから読む init.vim (_vimrc) の割り当てが勝つ
eq('the selection stays after copying, as in Windows apps', vim.fn.mode(), 's')
keys('<Esc>')
vim.cmd('nnoremap <C-S> <Cmd>let g:mine = 1<CR>')
eq('a mapping defined later overrides ours', vim.fn.maparg('<C-S>', 'n'), '<Cmd>let g:mine = 1<CR>')
keys('<C-S>')
eq('and it runs', vim.g.mine, 1)
"#,
        );
    }
}
