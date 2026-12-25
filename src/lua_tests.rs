//! nvim 側に仕込む Lua (SETUP_LUA) のテスト。素の nvim (--clean: _vimrc もプラグインも読まない) で動かす。
//! nvim が PATH になければ飛ばす。

use crate::keys::tests::run_nvim_lua;

/// SETUP_LUA を読み込んだ nvim で body を実行し、失敗があれば panic する
pub(crate) fn lua_test(body: &str) {
    let harness = r#"
local fails = {}
function eq(name, got, want)
  if not vim.deep_equal(got, want) then
    table.insert(fails, name .. ': ' .. vim.inspect(got) .. ' ~= ' .. vim.inspect(want))
  end
end
function ok(name, cond) if not cond then table.insert(fails, name) end end
function reset()
  vim.cmd('silent! tabonly!')
  vim.cmd('silent! only!')
  vim.cmd('silent! %bwipeout!')
end
-- テスト用の作業ディレクトリ (終わったら消す)
TMP = vim.fn.tempname()
vim.fn.mkdir(TMP, 'p')
function path(name) return TMP .. '\\' .. name end
function write(name, lines) vim.fn.writefile(lines, path(name)) return path(name) end
function same_path(a, b) return vim.fs.normalize(a):lower() == vim.fs.normalize(b):lower() end
function bufname() return vim.api.nvim_buf_get_name(0) end
"#;
    let tail = r#"
vim.fn.delete(TMP, 'rf')
io.stdout:write('FAILS=' .. #fails .. '\n' .. table.concat(fails, '\n') .. '\n')
"#;
    let lua = format!("{}\n{harness}\nlocal ok_, err = pcall(function()\n{body}\nend)\nif not ok_ then table.insert(fails, 'error: ' .. tostring(err)) end\n{tail}", crate::SETUP_LUA);
    let Some(out) = run_nvim_lua(&lua) else {
        eprintln!("nvim がないので飛ばす");
        return;
    };
    assert!(out.contains("FAILS=0"), "{out}");
}

// ===== ファイルのドロップ (nvimgui_open_at) =====

#[test]
fn prewarm_leaves_no_trace_and_loads_filetype_support() {
    // 待機ウィンドウの空打ち: 開いた跡を残さず、ファイルを開くのに要るものが読み込まれている
    let body = format!(
        r##"
      local before = #vim.fn.getscriptinfo()
      -- 起動時に autocmd が付けた表示の設定と、プラグインの BufEnter の代わり
      local cur = vim.api.nvim_get_current_buf()
      vim.wo.statusline = 'MY STATUS'
      vim.opt_local.listchars = 'eol:$'
      vim.b.marker = 'kept'
      local events = {{}}
      vim.api.nvim_create_autocmd({{ 'BufEnter', 'BufWinEnter', 'WinEnter', 'BufReadPost' }}, {{ callback = function(a) table.insert(events, a.event) end }})
      local r = (function()
{}
      end)()
      ok('かかった時間 (数値) を返す: ' .. tostring(r), type(r) == 'number')
      eq('バッファは 1 つ', #vim.api.nvim_list_bufs(), 1)
      eq('表示中のバッファはそのまま', vim.api.nvim_get_current_buf(), cur)
      eq('ステータスラインの設定が残る', vim.wo.statusline, 'MY STATUS')
      eq('listchars の設定が残る', vim.opt_local.listchars:get().eol, '$')
      eq('バッファの変数が残る', vim.b.marker, 'kept')
      eq('イベントは読み込みの分だけ (BufEnter・BufWinEnter は起こさない: 履歴を付けるプラグインを動かさない)', events, {{ 'BufReadPost' }})
      eq('eventignore は元に戻る', vim.o.eventignore, '')
      eq('無名のバッファに戻る', bufname(), '')
      ok('変更なし', not vim.bo.modified)
      eq('中身は空', vim.api.nvim_buf_get_lines(0, 0, -1, false), {{ '' }})
      eq('代替ファイルなし', vim.fn.bufname('#'), '')
      eq('ジャンプリストは空', #vim.fn.getjumplist()[1], 0)
      eq('ウィンドウは 1 つ', #vim.api.nvim_list_wins(), 1)
      eq('タブは 1 つ', #vim.api.nvim_list_tabpages(), 1)
      ok('一時ファイルは消えている', #vim.fn.glob(vim.fn.fnamemodify(vim.fn.tempname(), ':h') .. '/*/wingnvim-prewarm.txt', false, true) == 0)
      ok('スクリプトが読み込まれた', #vim.fn.getscriptinfo() > before)
      -- そのあと普通にファイルを開ける (空のバッファを使い回す)
      local a = write('a.txt', {{ 'A' }})
      nvimgui_open_at(-1, -1, a)
      ok('ファイルを開ける', same_path(bufname(), a))
      eq('タブは増えない', #vim.api.nvim_list_tabpages(), 1)
    "##,
        crate::standby::PREWARM_LUA
    );
    lua_test(&body);
}

#[test]
fn report_files_lists_loaded_files_with_stamp_and_visibility() {
    lua_test(r#"
      local a = write('a.txt', { 'A' })
      local b = write('b.txt', { 'B', 'B' })
      vim.cmd('edit ' .. vim.fn.fnameescape(a))
      vim.cmd('edit ' .. vim.fn.fnameescape(b))
      vim.cmd('enew')
      local l = nvimgui_report_files()
      eq('ファイルのあるバッファだけ', #l, 2)
      local by = {}
      for _, e in ipairs(l) do by[vim.fn.fnamemodify(e[1], ':t')] = e end
      local st = vim.uv.fs_stat(a)
      eq('基準は読み込んだときの時刻とサイズ', { by['a.txt'][3], by['a.txt'][4], by['a.txt'][5] }, { st.mtime.sec, st.mtime.nsec, st.size })
      eq('バッファ番号', by['b.txt'][2], vim.fn.bufnr(b))
      eq('表示していない', by['a.txt'][6], false)
      vim.cmd('buffer ' .. vim.fn.bufnr(b))
      l = nvimgui_report_files()
      for _, e in ipairs(l) do by[vim.fn.fnamemodify(e[1], ':t')] = e end
      eq('表示中', by['b.txt'][6], true)
      -- 外で書き換えられても、基準は変わらない (GUI が違いに気づけるように)
      vim.uv.sleep(20)
      vim.fn.writefile({ 'A', 'changed outside' }, a)
      l = nvimgui_report_files()
      for _, e in ipairs(l) do by[vim.fn.fnamemodify(e[1], ':t')] = e end
      eq('外の変更では基準を動かさない', by['a.txt'][5], st.size)
      -- 保存したら基準が新しくなる
      vim.cmd('write')
      vim.fn.setline(1, 'B2 longer line')
      vim.cmd('write')
      l = nvimgui_report_files()
      for _, e in ipairs(l) do by[vim.fn.fnamemodify(e[1], ':t')] = e end
      eq('保存で基準が新しくなる', by['b.txt'][5], vim.uv.fs_stat(b).size)
    "#);
}

#[test]
fn checktime_checks_only_the_given_buffer() {
    lua_test(r#"
      local a = write('a.txt', { 'one' })
      local b = write('b.txt', { 'one' })
      vim.o.autoread = true
      vim.cmd('edit ' .. vim.fn.fnameescape(a)); local ba = vim.fn.bufnr()
      vim.cmd('edit ' .. vim.fn.fnameescape(b)); local bb = vim.fn.bufnr()
      local line = function(buf) return vim.api.nvim_buf_get_lines(buf, 0, 1, false)[1] end
      vim.uv.sleep(1100)
      vim.fn.writefile({ 'two', 'x' }, a)
      vim.fn.writefile({ 'two', 'y' }, b)
      -- フォーカスが戻ったイベントだけでは読み直さない (全バッファの確認を nvim にさせない)
      vim.api.nvim_exec_autocmds('FocusGained', { modeline = false })
      eq('FocusGained だけでは a はそのまま', line(ba), 'one')
      eq('FocusGained だけでは b はそのまま', line(bb), 'one')
      nvimgui_checktime(ba)
      eq('頼んだ a は読み直す', line(ba), 'two')
      eq('頼んでいない b はそのまま', line(bb), 'one')
      local st = vim.uv.fs_stat(a)
      local l = nvimgui_report_files()
      for _, e in ipairs(l) do
        if e[2] == ba then eq('確認のあと基準が新しくなる', { e[3], e[4], e[5] }, { st.mtime.sec, st.mtime.nsec, st.size }) end
      end
      nvimgui_checktime(bb)
      eq('b も頼めば読み直す', line(bb), 'two')
      -- 消したバッファを頼まれても落ちない
      vim.cmd('bwipeout! ' .. ba)
      nvimgui_checktime(ba)
      ok('消えたバッファでも落ちない', true)
    "#);
}

#[test]
fn deleted_file_keeps_the_buffer_and_write_creates_it_again() {
    lua_test(r#"
      local a = write('a.txt', { 'one', 'two' })
      vim.cmd('edit ' .. vim.fn.fnameescape(a)); local ba = vim.fn.bufnr()
      local reasons = {}
      vim.api.nvim_create_autocmd('FileChangedShell', { callback = function() table.insert(reasons, vim.v.fcs_reason) end })
      vim.fn.delete(a)
      nvimgui_checktime(ba)
      eq('nvim が「消された」と気づく', reasons, { 'deleted' })
      eq('バッファの中身は残る', vim.api.nvim_buf_get_lines(ba, 0, -1, false), { 'one', 'two' })
      local e = nvimgui_report_files()[1]
      eq('基準は「ファイルなし」になる (何度も知らせない)', e[5], -1)
      vim.cmd('silent write')
      eq(':w で新しく作られる', vim.fn.readfile(a), { 'one', 'two' })
      eq('保存で基準が戻る', nvimgui_report_files()[1][5], vim.uv.fs_stat(a).size)
    "#);
}

#[test]
fn unreachable_message_names_the_file_and_counts_the_rest() {
    lua_test(r#"
      local a = write('a.txt', { 'A' })
      local b = write('b.txt', { 'B' })
      vim.cmd('edit ' .. vim.fn.fnameescape(a)); local ba = vim.fn.bufnr()
      vim.cmd('edit ' .. vim.fn.fnameescape(b)); local bb = vim.fn.bufnr()
      local m = nvimgui_unreachable({ ba })
      ok('ファイル名が入る: ' .. tostring(m), m:find('a.txt', 1, true) ~= nil and m:find('保存先に接続できません', 1, true) ~= nil)
      ok('1 件なら「ほか」は付かない', m:find('ほか', 1, true) == nil)
      m = nvimgui_unreachable({ ba, bb, 9999 })
      ok('複数は 1 つの文にまとめる: ' .. tostring(m), m:find('ほか 1 件', 1, true) ~= nil)
      eq('消えたバッファだけなら何も出さない', nvimgui_unreachable({ 9999 }), nil)
      ok('バッファはそのまま', vim.api.nvim_buf_get_lines(ba, 0, 1, false)[1] == 'A')
    "#);
}

#[test]
fn open_at_drop_opens_first_and_lists_rest() {
    lua_test(r#"
      local a = write('a.txt', { 'A' })
      local b = write('b.txt', { 'B' })
      nvimgui_open_at(0, 0, a, b)
      ok('先頭のファイルを開く', same_path(bufname(), a))
      ok('2 つ目はバッファリストに入る', vim.fn.buflisted(vim.fn.bufnr(b)) == 1)
      eq('2 つ目はまだ表示しない', #vim.api.nvim_list_wins(), 1)
      eq('タブは増えない', #vim.api.nvim_list_tabpages(), 1)
    "#);
}

#[test]
fn open_without_position_uses_new_tabs() {
    // ダブルクリックなど (場所の指定なし): 新しいタブで開く
    lua_test(r#"
      local a = write('a.txt', { 'A' })
      local b = write('b.txt', { 'B' })
      local c = write('c.txt', { 'C' })
      nvimgui_open_at(-1, -1, a)
      eq('空のタブはそのまま使う', #vim.api.nvim_list_tabpages(), 1)
      ok('a を開く', same_path(bufname(), a))
      nvimgui_open_at(-1, -1, b)
      eq('新しいタブ', #vim.api.nvim_list_tabpages(), 2)
      ok('b を表示', same_path(bufname(), b))
      eq('b は 2 つ目のタブ', vim.fn.tabpagenr(), 2)
      vim.cmd('tabfirst')
      ok('a は元のタブに残る', same_path(bufname(), a))
      nvimgui_open_at(-1, -1, b)
      eq('表示中のファイルはタブを増やさない', #vim.api.nvim_list_tabpages(), 2)
      eq('そのタブへ移る', vim.fn.tabpagenr(), 2)
      nvimgui_open_at(-1, -1, c, a)
      eq('複数: まだないものだけタブが増える', #vim.api.nvim_list_tabpages(), 3)
      ok('先頭のファイルを表示', same_path(bufname(), c))
    "#);
}

#[test]
fn open_without_position_keeps_edited_unnamed_buffer() {
    lua_test(r#"
      vim.api.nvim_buf_set_lines(0, 0, -1, false, { 'memo' })
      local buf = vim.api.nvim_get_current_buf()
      local a = write('a.txt', { 'A' })
      nvimgui_open_at(-1, -1, a)
      eq('書きかけの無名バッファは残して新しいタブ', #vim.api.nvim_list_tabpages(), 2)
      ok('a を開く', same_path(bufname(), a))
      eq('無名バッファの中身', vim.api.nvim_buf_get_lines(buf, 0, -1, false), { 'memo' })
    "#);
}

#[test]
fn open_at_does_not_expand_special_chars() {
    // ファイル名の % # [ ] スペース 日本語 を展開・解釈しない
    lua_test(r#"
      for _, n in ipairs({ 'a b.txt', '100%.txt', '#x.txt', '[x].txt', '日本語 ファイル.txt', 'a$HOME.txt', '{a,b}.txt' }) do
        reset()
        local p = write(n, { n })
        nvimgui_open_at(-1, -1, p)
        ok('開く: ' .. n, same_path(bufname(), p))
        eq('中身: ' .. n, vim.api.nvim_buf_get_lines(0, 0, -1, false), { n })
      end
    "#);
}

#[test]
fn open_at_targets_window_under_cursor() {
    // 縦分割の右の窓の上に落としたら右の窓で開く
    lua_test(r#"
      vim.cmd('vsplit')
      local wins = vim.api.nvim_tabpage_list_wins(0)
      local right
      for _, w in ipairs(wins) do if vim.fn.win_screenpos(w)[2] > 1 then right = w end end
      vim.api.nvim_set_current_win(wins[1] == right and wins[2] or wins[1])
      local p = write('r.txt', { 'R' })
      local col = vim.fn.win_screenpos(right)[2] - 1 + 2
      nvimgui_open_at(3, col, p)
      eq('右の窓に移る', vim.api.nvim_get_current_win(), right)
      ok('右の窓で開く', same_path(vim.api.nvim_buf_get_name(vim.api.nvim_win_get_buf(right)), p))
    "#);
}

#[test]
fn open_at_outside_windows_uses_current() {
    lua_test(r#"
      local p = write('c.txt', { 'C' })
      local cur = vim.api.nvim_get_current_win()
      nvimgui_open_at(999, 999, p)
      eq('現在の窓', vim.api.nvim_get_current_win(), cur)
      ok('開く', same_path(bufname(), p))
      nvimgui_open_at(0, 0)
      ok('空の一覧は何もしない', same_path(bufname(), p))
    "#);
}

// ===== タブを別ウィンドウへ移す: 送る側 (nvimgui_take_tab) =====

#[test]
fn take_tab_named_unmodified() {
    lua_test(r#"
      local p = write('t.txt', { 'x' })
      vim.cmd('edit ' .. vim.fn.fnameescape(p))
      vim.cmd('tabnew ' .. vim.fn.fnameescape(write('u.txt', { 'y' })))
      local tab = vim.api.nvim_get_current_tabpage()
      local buf = vim.api.nvim_get_current_buf()
      local r = nvimgui_take_tab(tab)
      ok('名前はフルパス', same_path(r[1], path('u.txt')))
      eq('未変更', r[2], false)
      eq('最後のタブではない', r[3], false)
      eq('バッファを閉じた', r[4], true)
      eq('無名ではない', r[5], nil)
      ok('バッファが消える (スワップも消える)', not vim.api.nvim_buf_is_valid(buf) or vim.fn.buflisted(buf) == 0)
      eq('タブも閉じる', #vim.api.nvim_list_tabpages(), 1)
    "#);
}

#[test]
fn take_tab_modified_carries_text_and_undo() {
    // 名前あり・未保存: 中身と undo の履歴を持っていき、バッファは閉じる (スワップも消える)
    lua_test(r#"
      local p = write('m.txt', { 'x' })
      vim.cmd('edit ' .. vim.fn.fnameescape(p))
      vim.cmd('tabnew')
      vim.cmd('edit ' .. vim.fn.fnameescape(write('m2.txt', { 'orig' })))
      vim.api.nvim_buf_set_lines(0, 0, -1, false, { 'changed', '日本語' })
      local buf = vim.api.nvim_get_current_buf()
      local swap = vim.fn.swapname(buf)
      local undo = path('m2.undo')
      local r = nvimgui_take_tab(vim.api.nvim_get_current_tabpage(), undo)
      ok('名前', same_path(r[1], path('m2.txt')))
      eq('変更あり', r[2], true)
      eq('閉じた', r[4], true)
      eq('中身', r[5], 'changed\n日本語')
      ok('undo の履歴を書き出した', vim.fn.filereadable(undo) == 1)
      ok('バッファが消える', not vim.api.nvim_buf_is_valid(buf) or vim.fn.buflisted(buf) == 0)
      ok('スワップも消える', swap == '' or vim.fn.filereadable(swap) == 0)
      eq('タブも閉じる', #vim.api.nvim_list_tabpages(), 1)
      eq('ファイルは書き換えない', vim.fn.readfile(path('m2.txt')), { 'orig' })
    "#);
}

#[test]
fn take_tab_shown_elsewhere_leaves_read_only_view() {
    // 他のタブにも表示している未保存のバッファ: 中身と undo を持っていき、残りの表示は読み取り専用の
    // ファイルの内容 (保存済みの版) にする。スワップはやめる (送り先で警告が出ない)。移したタブだけ閉じる
    lua_test(r#"
      local p = write('ms.txt', { 'disk' })
      local q = write('other.txt', { 'o' })
      vim.cmd('edit ' .. vim.fn.fnameescape(q))
      vim.cmd('vsplit ' .. vim.fn.fnameescape(p))
      vim.api.nvim_buf_set_lines(0, 0, -1, false, { 'changed' })
      local buf = vim.api.nvim_get_current_buf()
      local swap = vim.fn.swapname(buf)
      vim.cmd('tab split')
      local undo = path('ms.undo')
      local r = nvimgui_take_tab(vim.api.nvim_get_current_tabpage(), undo)
      eq('処理した', r[4], true)
      eq('最後のタブではない', r[3], false)
      eq('中身', r[5], 'changed')
      ok('undo の履歴を書き出した', vim.fn.filereadable(undo) == 1)
      eq('移したタブだけ閉じる', { #vim.api.nvim_list_tabpages(), #vim.api.nvim_list_wins() }, { 1, 2 })
      ok('バッファは残る', vim.api.nvim_buf_is_loaded(buf))
      eq('ファイルの内容に戻る', vim.api.nvim_buf_get_lines(buf, 0, -1, false), { 'disk' })
      eq('未変更', vim.bo[buf].modified, false)
      eq('読み取り専用', { vim.bo[buf].readonly, vim.bo[buf].modifiable }, { true, false })
      eq('スワップなし', vim.bo[buf].swapfile, false)
      ok('スワップのファイルも消える', swap == '' or vim.fn.filereadable(swap) == 0)
      eq('ファイルは書き換えない', vim.fn.readfile(p), { 'disk' })
    "#);
}

#[test]
fn read_only_view_follows_saves_elsewhere() {
    // 読み取り専用で残した表示は、送り先で保存されたら読み直せる (autoread なら :checktime で自動、
    // そうでなければ Vim の「ファイルが変更されました。読み込みますか？」)
    lua_test(r#"
      local p = write('f.txt', { 'v1' })
      vim.cmd('edit ' .. vim.fn.fnameescape(p))
      vim.cmd('tab split')
      local buf = vim.api.nvim_get_current_buf()
      nvimgui_take_tab(vim.api.nvim_get_current_tabpage(), path('f.undo'))
      vim.o.autoread = true
      vim.fn.writefile({ 'v2', 'saved elsewhere' }, p)
      vim.cmd('sleep 1100m')
      vim.cmd('silent! checktime')
      eq('読み直す', vim.api.nvim_buf_get_lines(buf, 0, -1, false), { 'v2', 'saved elsewhere' })
      eq('読み取り専用のまま', vim.bo[buf].modifiable, false)
    "#);
}

#[test]
fn take_tab_unnamed_shown_elsewhere() {
    // 無名: 中身を持っていき、残りの表示は保存の対象にしない読み取り専用の写し (閉じるときに聞かれない)
    lua_test(r#"
      vim.cmd('tabnew')
      vim.api.nvim_buf_set_lines(0, 0, -1, false, { 'scratch' })
      local buf = vim.api.nvim_get_current_buf()
      vim.cmd('tab split')
      local r = nvimgui_take_tab(vim.api.nvim_get_current_tabpage(), path('u.undo'))
      eq('中身', r[5], 'scratch')
      eq('写しは残る', vim.api.nvim_buf_get_lines(buf, 0, -1, false), { 'scratch' })
      eq('保存の対象にしない', vim.bo[buf].buftype, 'nofile')
      eq('読み取り専用', vim.bo[buf].modifiable, false)
      eq('未保存の確認に出ない', nvimgui_modified(), {})
    "#);
}

#[test]
fn moving_back_reclaims_read_only_view() {
    // 読み取り専用で残した表示のあるウィンドウへ、また移してきた: 編集できるバッファに戻って中身と undo を受け取る
    lua_test(r#"
      local p = write('back.txt', { 'disk' })
      vim.cmd('edit ' .. vim.fn.fnameescape(p))
      vim.cmd('normal! ccedited')
      local want = vim.api.nvim_buf_get_lines(0, 0, -1, false)
      local buf = vim.api.nvim_get_current_buf()
      vim.cmd('tab split')
      local undo = path('back.undo')
      local r = nvimgui_take_tab(vim.api.nvim_get_current_tabpage(), undo)
      eq('読み取り専用で残る', vim.bo[buf].modifiable, false)
      -- (送り先で編集を続けて) 戻ってきた
      nvimgui_receive_text(r[5], true, r[1], undo)
      eq('同じバッファ', vim.api.nvim_get_current_buf(), buf)
      eq('中身', vim.api.nvim_buf_get_lines(0, 0, -1, false), want)
      eq('編集できる', { vim.bo.modifiable, vim.bo.readonly, vim.bo.swapfile }, { true, false, true })
      eq('未保存', vim.bo.modified, true)
      vim.cmd('silent normal! u')
      eq('undo も戻る', vim.api.nvim_buf_get_lines(0, 0, -1, false), { 'disk' })
      vim.cmd('silent! %bwipeout!')
    "#);
}

#[test]
fn moving_back_unmodified_reclaims_read_only_view() {
    // 未変更のタブを移して (読み取り専用で残り)、名前だけで戻ってきた: 編集できる状態に戻る
    lua_test(r#"
      local p = write('back2.txt', { 'disk' })
      vim.cmd('edit ' .. vim.fn.fnameescape(p))
      vim.cmd('tab split')
      local buf = vim.api.nvim_get_current_buf()
      local r = nvimgui_take_tab(vim.api.nvim_get_current_tabpage(), path('b2.undo'))
      eq('名前だけ', r[5], nil)
      vim.fn.writefile({ 'saved there' }, p)
      nvimgui_receive_tab(r[1])
      eq('同じバッファ', vim.api.nvim_get_current_buf(), buf)
      eq('編集できる', { vim.bo.modifiable, vim.bo.readonly, vim.bo.swapfile }, { true, false, true })
      eq('ファイルを読み直す', vim.api.nvim_buf_get_lines(0, 0, -1, false), { 'saved there' })
    "#);
}

#[test]
fn modified_named_round_trip_keeps_undo() {
    // 送る側で取り出した名前あり・未保存のバッファを受け取る側で開き直す:
    // 同じファイル名・同じ中身・未保存のまま、u で編集前に戻せる
    lua_test(r#"
      local p = write('rt 100% #.txt', { 'one', 'two' })
      vim.cmd.edit({ args = { write('first.txt', { 'f' }) }, magic = { file = false } })
      vim.cmd.tabnew({ args = { p }, magic = { file = false } })
      vim.cmd('normal! ggdd')
      vim.cmd('normal! Gothree')
      local want = vim.api.nvim_buf_get_lines(0, 0, -1, false)
      local undo = path('rt.undo')
      local r = nvimgui_take_tab(vim.api.nvim_get_current_tabpage(), undo)
      eq('閉じた', r[4], true)
      nvimgui_receive_text(r[5], true, r[1], undo)
      eq('タブが増える', #vim.api.nvim_list_tabpages(), 2)
      ok('同じファイル', same_path(bufname(), p))
      eq('中身', vim.api.nvim_buf_get_lines(0, 0, -1, false), want)
      eq('未保存のまま', vim.bo.modified, true)
      ok('undo のファイルは消す', vim.fn.filereadable(undo) == 0)
      vim.cmd('silent normal! u')
      vim.cmd('silent normal! u')
      eq('u で編集前に戻る', vim.api.nvim_buf_get_lines(0, 0, -1, false), { 'one', 'two' })
      eq('ファイルは書き換えない', vim.fn.readfile(p), { 'one', 'two' })
      vim.cmd('silent! %bwipeout!')
    "#);
}

#[test]
fn receive_named_text_into_current_buffer() {
    // 新しいウィンドウ (--text-file) のとき: 現在のバッファでファイルを開いて中身を入れる。undo のファイルがなくてもよい
    lua_test(r#"
      local p = write('cur.txt', { 'disk' })
      nvimgui_receive_text('a\nb', false, p, path('none.undo'))
      eq('タブは増えない', #vim.api.nvim_list_tabpages(), 1)
      ok('同じファイル', same_path(bufname(), p))
      eq('中身', vim.api.nvim_buf_get_lines(0, 0, -1, false), { 'a', 'b' })
      eq('未保存扱い', vim.bo.modified, true)
      vim.cmd('silent! %bwipeout!')
    "#);
}

#[test]
fn take_tab_unnamed_carries_text() {
    lua_test(r#"
      vim.cmd('tabnew')
      vim.api.nvim_buf_set_lines(0, 0, -1, false, { 'line1', '', 'line3 <tab>', '日本語' })
      local r = nvimgui_take_tab(vim.api.nvim_get_current_tabpage())
      eq('無名', r[1], '')
      eq('中身', r[5], 'line1\n\nline3 <tab>\n日本語')
      eq('閉じた', r[4], true)
      eq('タブも閉じる', #vim.api.nvim_list_tabpages(), 1)
    "#);
}

#[test]
fn take_last_tab() {
    lua_test(r#"
      vim.cmd('edit ' .. vim.fn.fnameescape(write('last.txt', { 'z' })))
      local r = nvimgui_take_tab(vim.api.nvim_get_current_tabpage())
      eq('最後のタブ (ウィンドウを閉じる)', r[3], true)
      eq('閉じた', r[4], true)
      eq('タブは残る (空バッファ)', #vim.api.nvim_list_tabpages(), 1)
      eq('空バッファ', bufname(), '')
    "#);
}

// ===== タブを受け取る側 (nvimgui_receive_tab / nvimgui_receive_text) =====

#[test]
fn receive_tab_opens_new_tabs() {
    lua_test(r#"
      local a = write('ra.txt', { 'a' })
      local b = write('#r [b] 100%.txt', { 'b' })
      nvimgui_receive_tab(a, b)
      eq('タブが 2 枚増える', #vim.api.nvim_list_tabpages(), 3)
      ok('最後に開いたタブ', same_path(bufname(), b))
      eq('中身', vim.api.nvim_buf_get_lines(0, 0, -1, false), { 'b' })
    "#);
}

#[test]
fn text_round_trip_between_windows() {
    // 送る側で取り出した無名バッファの中身を、受け取る側で同じ行に戻せる
    lua_test(r#"
      local cases = {
        { 'a' },
        { '' },
        { 'a', '', '' },
        { '  indent', '\ttab', 'crlf?\r', '<lt> <CR> %s #', '絵文字 😀 𠮷' },
      }
      for i, lines in ipairs(cases) do
        reset()
        vim.cmd('tabnew')
        vim.api.nvim_buf_set_lines(0, 0, -1, false, lines)
        local r = nvimgui_take_tab(vim.api.nvim_get_current_tabpage())
        nvimgui_receive_text(r[5], true)
        eq('行 ' .. i, vim.api.nvim_buf_get_lines(0, 0, -1, false), lines)
        eq('無名のまま ' .. i, bufname(), '')
      end
    "#);
}

#[test]
fn receive_text_into_current_buffer() {
    lua_test(r#"
      nvimgui_receive_text('x\ny', false)
      eq('タブは増えない', #vim.api.nvim_list_tabpages(), 1)
      eq('中身', vim.api.nvim_buf_get_lines(0, 0, -1, false), { 'x', 'y' })
      eq('未保存扱い', vim.bo.modified, true)
    "#);
}

// ===== 閉じるときの保存確認 (nvimgui_modified / nvimgui_show_buf / nvimgui_write_buf) =====

#[test]
fn modified_lists_only_normal_buffers() {
    lua_test(r#"
      vim.cmd('edit ' .. vim.fn.fnameescape(write('m1.txt', { '1' })))
      vim.api.nvim_buf_set_lines(0, 0, -1, false, { 'changed' })
      local m1 = vim.api.nvim_get_current_buf()
      vim.cmd('enew')
      vim.api.nvim_buf_set_lines(0, 0, -1, false, { 'noname' })
      local noname = vim.api.nvim_get_current_buf()
      -- scratch (nofile) は対象外
      vim.cmd('enew')
      vim.bo.buftype = 'nofile'
      vim.api.nvim_buf_set_lines(0, 0, -1, false, { 'scratch' })
      -- 未変更は対象外
      vim.cmd('edit ' .. vim.fn.fnameescape(write('clean.txt', { 'c' })))
      local list = nvimgui_modified()
      local nums = {}
      for _, e in ipairs(list) do nums[#nums + 1] = e[1] end
      table.sort(nums)
      local want = { m1, noname }
      table.sort(want)
      eq('変更のある通常バッファだけ', nums, want)
    "#);
}

#[test]
fn show_buf_switches_or_opens_tab() {
    lua_test(r#"
      vim.cmd('edit ' .. vim.fn.fnameescape(write('sb1.txt', { '1' })))
      local b1 = vim.api.nvim_get_current_buf()
      vim.cmd('tabnew')
      nvimgui_show_buf(b1)
      eq('表示中の窓へ移る', vim.api.nvim_get_current_buf(), b1)
      eq('1 枚目のタブ', vim.api.nvim_tabpage_get_number(0), 1)
      vim.cmd('badd ' .. vim.fn.fnameescape(write('sb2.txt', { '2' })))
      local b2 = vim.fn.bufnr(path('sb2.txt'))
      local n = #vim.api.nvim_list_tabpages()
      nvimgui_show_buf(b2)
      eq('表示されていなければ新しいタブで', #vim.api.nvim_list_tabpages(), n + 1)
      eq('そのバッファ', vim.api.nvim_get_current_buf(), b2)
    "#);
}

#[test]
fn write_buf_saves_and_reports_errors() {
    lua_test(r#"
      vim.cmd('edit ' .. vim.fn.fnameescape(write('w.txt', { 'old' })))
      local b = vim.api.nvim_get_current_buf()
      vim.api.nvim_buf_set_lines(b, 0, -1, false, { 'new' })
      eq('現在の名前で保存', nvimgui_write_buf(b, ''), '')
      eq('中身', vim.fn.readfile(path('w.txt')), { 'new' })
      eq('未変更になる', vim.bo[b].modified, false)
      -- 無名バッファに名前を付けて保存 (名前に % # を含む)
      vim.cmd('enew')
      local nb = vim.api.nvim_get_current_buf()
      vim.api.nvim_buf_set_lines(nb, 0, -1, false, { 'saved' })
      eq('名前を付けて保存', nvimgui_write_buf(nb, path('as %#.txt')), '')
      eq('保存先', vim.fn.readfile(path('as %#.txt')), { 'saved' })
      -- 保存できない場所はエラー文字列を返す
      vim.cmd('enew')
      local eb = vim.api.nvim_get_current_buf()
      vim.api.nvim_buf_set_lines(eb, 0, -1, false, { 'x' })
      local err = nvimgui_write_buf(eb, path('no\\such\\dir\\x.txt'))
      ok('失敗の理由を返す: ' .. err, err ~= '')
      eq('変更は残る', vim.bo[eb].modified, true)
    "#);
}

// ===== ファイルを選ぶダイアログ (:WingnvimOpen / :WingnvimSaveAs) =====

#[test]
fn browse_args_start_in_the_folder_of_the_current_file() {
    lua_test(r#"
      vim.fn.mkdir(path('sub'), 'p')
      vim.cmd('edit ' .. vim.fn.fnameescape(write('sub\\a.txt', { 'a' })))
      local b = vim.api.nvim_get_current_buf()
      local a = nvimgui_browse_args(false, '')
      ok('いまのファイルのフォルダ: ' .. a[1], same_path(a[1], path('sub')))
      eq('開くときは名前を入れない', a[2], '')
      eq('バッファ', a[3], b)
      eq('保存のときは、いまの名前', nvimgui_browse_args(true, '')[2], 'a.txt')
      -- フォルダを指定したら、そこ
      ok('指定したフォルダ', same_path(nvimgui_browse_args(false, TMP)[1], TMP))
      -- ないフォルダ・無名バッファ・ターミナルは、カレントディレクトリ
      ok('ないフォルダ', same_path(nvimgui_browse_args(false, path('none'))[1], vim.fn.getcwd()))
      vim.cmd('enew')
      local n = nvimgui_browse_args(true, '')
      ok('無名バッファ', same_path(n[1], vim.fn.getcwd()))
      eq('無名バッファの名前', n[2], '')
      eq('コマンドがある', { vim.fn.exists(':WingnvimOpen'), vim.fn.exists(':WingnvimSaveAs') }, { 2, 2 })
    "#);
}

#[test]
fn browse_done_opens_and_saves_as() {
    lua_test(r#"
      -- 開く (名前に % # を含む)
      local f = write('o %#.txt', { 'opened' })
      eq('開く', nvimgui_browse_done(false, 0, f), '')
      ok('開いたファイル', same_path(bufname(), f))
      eq('中身', vim.api.nvim_buf_get_lines(0, 0, -1, false), { 'opened' })
      -- 名前を付けて保存: バッファの名前が変わり、未変更になる
      local b = vim.api.nvim_get_current_buf()
      vim.api.nvim_buf_set_lines(b, 0, -1, false, { 'edited' })
      eq('保存', nvimgui_browse_done(true, b, path('s.txt')), '')
      ok('名前が変わる', same_path(bufname(), path('s.txt')))
      eq('保存先', vim.fn.readfile(path('s.txt')), { 'edited' })
      eq('未変更になる', vim.bo[b].modified, false)
      eq('元のファイルはそのまま', vim.fn.readfile(f), { 'opened' })
      -- ダイアログが上書きを確かめているので、あるファイルにも保存する
      vim.api.nvim_buf_set_lines(b, 0, -1, false, { 'again' })
      eq('上書き', nvimgui_browse_done(true, b, f), '')
      eq('上書きした中身', vim.fn.readfile(f), { 'again' })
      -- 変更があるバッファの上には開かない (理由を返し、変更は残る)
      vim.api.nvim_buf_set_lines(b, 0, -1, false, { 'dirty' })
      vim.o.hidden = false
      local err = nvimgui_browse_done(false, 0, path('s.txt'))
      ok('開けない理由を返す: ' .. err, err:find('E37') ~= nil)
      eq('変更は残る', vim.api.nvim_buf_get_lines(b, 0, -1, false), { 'dirty' })
      -- 保存できない場所・なくなったバッファ
      ok('保存できない', nvimgui_browse_done(true, b, path('no\\such\\x.txt')) ~= '')
      ok('バッファがない', nvimgui_browse_done(true, 9999, path('z.txt')) ~= '')
    "#);
}

// ===== 印刷 (:WingnvimPrint) =====

#[test]
fn print_lines_carry_colours_from_syntax_and_treesitter() {
    lua_test(r#"
      -- 1 行ぶんの文字列をつなぎ直す / 色の付いた部分の文字列を集める
      local function text(l) local t = {} for i = 1, #l, 3 do t[#t + 1] = l[i] end return table.concat(t) end
      local function coloured(l) local t = {} for i = 1, #l, 3 do if l[i + 1] >= 0 then t[#t + 1] = l[i] end end return t end
      local src = { 'local x = 1 -- 日本語のコメント', '', 'return "s"' }
      -- ハイライトなし: そのまま 1 つ
      vim.api.nvim_buf_set_lines(0, 0, -1, false, src)
      eq('色なし', nvimgui_print_lines(0, 1, 3), { { src[1], -1, 0 }, { '', -1, 0 }, { src[3], -1, 0 } })
      eq('範囲', nvimgui_print_lines(0, 3, 3), { { src[3], -1, 0 } })
      -- 構文ハイライト
      vim.cmd('syntax on')
      vim.bo.syntax = 'lua'
      local buf = vim.api.nvim_get_current_buf()
      local s = nvimgui_print_lines(buf, 1, 3)
      eq('syntax: 行数', #s, 3)
      for i = 1, 3 do eq('syntax: 文字列は変わらない ' .. i, text(s[i]), src[i]) end
      ok('syntax: コメントに色: ' .. vim.inspect(s[1]), vim.tbl_contains(coloured(s[1]), '-- 日本語のコメント'))
      ok('syntax: 文字列に色: ' .. vim.inspect(s[3]), vim.tbl_contains(coloured(s[3]), '"s"'))
      eq('空行', s[2], { '', -1, 0 })
      -- 途中の行からでも同じ
      eq('syntax: 範囲', nvimgui_print_lines(buf, 3, 3)[1], s[3])
      -- treesitter
      vim.bo.syntax = ''
      vim.treesitter.start(buf, 'lua')
      local t = nvimgui_print_lines(buf, 1, 3)
      for i = 1, 3 do eq('treesitter: 文字列は変わらない ' .. i, text(t[i]), src[i]) end
      ok('treesitter: コメントに色: ' .. vim.inspect(t[1]), vim.tbl_contains(coloured(t[1]), '-- 日本語のコメント'))
      ok('treesitter: 文字列に色: ' .. vim.inspect(t[3]), vim.tbl_contains(coloured(t[3]), '"s"'))
      eq('treesitter: 範囲', nvimgui_print_lines(buf, 3, 3)[1], t[3])
      -- 太字・斜体
      vim.api.nvim_set_hl(0, '@comment.lua', { fg = '#112233', bold = true, italic = true })
      local c = nvimgui_print_lines(buf, 1, 1)[1]
      eq('色と書体', { c[#c - 2], c[#c - 1], c[#c] }, { '-- 日本語のコメント', 0x112233, 3 })
      eq('コマンドがある', { vim.fn.exists(':WingnvimPrint'), vim.fn.exists(':Hardcopy') }, { 2, 2 })
    "#);
}

// ===== スクロールバーのドラッグ (nvimgui_scroll_to) =====

#[test]
fn scroll_to_sets_topline_and_keeps_cursor_visible() {
    lua_test(r#"
      local lines = {}
      for i = 1, 200 do lines[i] = 'line ' .. i end
      vim.api.nvim_buf_set_lines(0, 0, -1, false, lines)
      vim.wo.wrap = false
      vim.o.scrolloff = 3
      local w = vim.api.nvim_get_current_win()
      local h = vim.api.nvim_win_get_height(w)
      vim.api.nvim_win_set_cursor(w, { 1, 0 })
      nvimgui_scroll_to(w, 50)
      eq('topline', vim.fn.line('w0'), 50)
      local cur = vim.fn.line('.')
      ok('カーソルは画面内 (scrolloff 込み): ' .. cur, cur >= 50 + 3 and cur <= 50 + h - 1 - 3)
      -- 上端
      nvimgui_scroll_to(w, 1)
      eq('先頭', vim.fn.line('w0'), 1)
      -- 範囲外はつまみの下端扱い: 最終行が画面の一番下
      nvimgui_scroll_to(w, 10000)
      eq('最終行が見える', vim.fn.line('w$'), 200)
      -- 0 以下は先頭
      nvimgui_scroll_to(w, -5)
      eq('負は先頭', vim.fn.line('w0'), 1)
    "#);
}

#[test]
fn scroll_to_bottom_with_wrapped_lines() {
    // 折り返しのある長い行でも、つまみを最下端にすると最終行が見える
    lua_test(r#"
      local lines = {}
      for i = 1, 60 do lines[i] = string.rep('x', i % 7 == 0 and 400 or 10) end
      vim.api.nvim_buf_set_lines(0, 0, -1, false, lines)
      vim.wo.wrap = true
      local w = vim.api.nvim_get_current_win()
      local h = vim.api.nvim_win_get_height(w)
      nvimgui_scroll_to(w, #lines - h + 1)
      eq('最終行', vim.fn.line('w$'), 60)
      local cur = vim.fn.line('.')
      ok('カーソルは画面内', cur >= vim.fn.line('w0') and cur <= vim.fn.line('w$'))
    "#);
}

#[test]
fn scroll_to_within_the_area_past_the_end() {
    // 最終行の下に何もない行が見えている状態から、つまみを少し戻す: 言われた topline になる
    // (最終行が一番下の位置まで飛ばない)。scrolloff があっても同じ
    lua_test(r#"
      local lines = {}
      for i = 1, 62 do lines[i] = 'line ' .. i end
      vim.api.nvim_buf_set_lines(0, 0, -1, false, lines)
      vim.wo.wrap = false
      local w = vim.api.nvim_get_current_win()
      local h = vim.api.nvim_win_get_height(w)
      for _, so in ipairs({ 0, 3, 999 }) do
        vim.o.scrolloff = so
        vim.cmd('normal! gg100\5')
        eq('Ctrl-E で最終行が最上行 so=' .. so, vim.fn.line('w0'), 62)
        -- (scrolloff=999 はカーソルを中央に保つので、末尾から離れた topline は 1 行ずれることがある。ここでは見ない)
        for _, t in ipairs(so == 999 and { 61, 58 } or { 61, 58, 62 - h + 2 }) do
          nvimgui_scroll_to(w, t)
          eq('topline so=' .. so .. ' t=' .. t, vim.fn.line('w0'), t)
          local cur = vim.fn.line('.')
          ok('カーソルは画面内 so=' .. so .. ' t=' .. t .. ': ' .. cur, cur >= t and cur <= 62)
        end
        -- 越えていないところからは、今までどおり最終行が一番下で止まる
        vim.cmd('normal! gg')
        nvimgui_scroll_to(w, 62)
        eq('末尾で止まる so=' .. so, vim.fn.line('w0'), 62 - h + 1)
      end
    "#);
}

#[test]
fn scroll_to_invalid_window_is_ignored() {
    lua_test(r#"
      nvimgui_scroll_to(99999, 10)
      ok('落ちない', true)
    "#);
}

// ===== 名前のないキー (nvimgui_rawkey) =====

#[test]
fn rawkey_only_when_mapped() {
    // nvim_input は入力待ちのときに処理されるので、ここでは送ったかどうかを記録して確かめる。
    // モードも差し替えて、モードごとの割り当てを見ているかを確かめる
    lua_test(r#"
      local sent = {}
      vim.api.nvim_input = function(k) table.insert(sent, k) return #k end
      local mode = 'n'
      vim.api.nvim_get_mode = function() return { mode = mode, blocking = false } end
      local key = '<Char-0xE01D>'
      for _, m in ipairs({ 'n', 'i', 'R', 'v', 'V', '\22', 'c', 't', 'no' }) do
        mode = m
        sent = {}
        nvimgui_rawkey(key)
        eq('割り当てなしは送らない: ' .. m, sent, {})
      end
      -- モードごとの割り当て: n / i / v / c / t
      local map_mode = { n = 'n', i = 'i', R = 'i', v = 'v', V = 'v', ['\22'] = 'v', c = 'c', t = 't', no = 'n' }
      for m, mm in pairs(map_mode) do
        vim.keymap.set(mm, key, '<Nop>')
        mode = m
        sent = {}
        nvimgui_rawkey(key)
        eq('割り当てがあれば送る: ' .. m, sent, { key })
        vim.keymap.del(mm, key)
        -- 他のモードの割り当てでは送らない
        local other = mm == 'n' and 'i' or 'n'
        vim.keymap.set(other, key, '<Nop>')
        sent = {}
        nvimgui_rawkey(key)
        eq('他のモードの割り当ては無関係: ' .. m, sent, {})
        vim.keymap.del(other, key)
      end
    "#);
}

// ===== スクロールバー用のウィンドウ情報 (nvimgui_wins) =====

#[test]
fn wins_report_geometry() {
    lua_test(r#"
      local lines = {}
      for i = 1, 120 do lines[i] = tostring(i) end
      vim.api.nvim_buf_set_lines(0, 0, -1, false, lines)
      vim.cmd('vsplit')
      vim.cmd('split')
      -- 浮動ウィンドウは含めない
      vim.api.nvim_open_win(vim.api.nvim_create_buf(false, true), false, { relative = 'editor', row = 1, col = 1, width = 5, height = 2 })
      local list = nvimgui_wins()
      eq('通常の窓 3 つ', #list, 3)
      for _, e in ipairs(list) do
        local w = e[1]
        local pos = vim.fn.win_screenpos(w)
        eq('行', e[2], pos[1] - 1)
        eq('列', e[3], pos[2] - 1)
        eq('幅', e[4], vim.api.nvim_win_get_width(w))
        eq('高さ', e[5], vim.api.nvim_win_get_height(w))
        eq('総行数', e[7], 120)
        eq('ステータス行あり', e[8], 1)
      end
      vim.o.laststatus = 3
      eq('全体のステータス行だけ', nvimgui_wins()[1][8], 0)
    "#);
}

// ===== WSL のパスの解釈 (WSL がなくても動く部分) =====

#[test]
fn wsl_path_parsing() {
    lua_test(r#"
      local i = nvimgui_wsl_info([[\\wsl.localhost\Ubuntu\home\u\a b.txt]])
      eq('distro', i.distro, 'Ubuntu')
      eq('linux', i.linux, '/home/u/a b.txt')
      eq('prefix', i.prefix, [[\\wsl.localhost\Ubuntu]])
      local j = nvimgui_wsl_info('//wsl$/Alma-10/etc/hosts')
      eq('wsl$ とスラッシュ', { j.distro, j.linux }, { 'Alma-10', '/etc/hosts' })
      eq('ルート', nvimgui_wsl_info([[\\wsl.localhost\Ubuntu]]).linux, '/')
      eq('WSL 以外', nvimgui_wsl_info([[C:\x.txt]]), nil)
      eq('他の UNC', nvimgui_wsl_info([[\\server\share\x]]), nil)
      eq('空', nvimgui_wsl_info(''), nil)
      eq('Linux → UNC', nvimgui_wsl_to_win(i, '/etc/hosts'), [[\\wsl.localhost\Ubuntu\etc\hosts]])
      eq('/mnt/c → C:', nvimgui_wsl_to_win(i, '/mnt/c/Users/x.txt'), [[C:\Users\x.txt]])
      eq('/mnt/d', nvimgui_wsl_to_win(i, '/mnt/d'), [[D:\]])
    "#);
}

#[test]
fn wsl_fix_can_be_turned_off() {
    // [wsl] fix = false (wingnvim.ini) なら WSL の autocmd を作らない。既定 (引数なし) では作る
    let body = format!(
        r#"
      local src = [=====[{}]=====]
      ok('既定は補正する', #vim.api.nvim_get_autocmds({{ group = 'nvimgui_wsl' }}) > 0)
      assert(load(src))({{ wsl_fix = false }})
      eq('fix = false', #vim.api.nvim_get_autocmds({{ group = 'nvimgui_wsl' }}), 0)
      assert(load(src))({{ wsl_fix = true }})
      ok('fix = true', #vim.api.nvim_get_autocmds({{ group = 'nvimgui_wsl' }}) > 0)
    "#,
        crate::SETUP_LUA
    );
    lua_test(&body);
}
