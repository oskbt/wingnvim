//! ext_linegrid のグリッド状態と redraw イベントの適用。

use crate::rpc::map_get;
use rmpv::Value;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rgb(pub u32);

/// 文字の下に引く線の種類
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Underline {
    Line,
    Curl,
    Double,
    Dotted,
    Dashed,
}

#[derive(Clone, Debug, Default)]
pub struct HlAttr {
    pub fg: Option<Rgb>,
    pub bg: Option<Rgb>,
    pub sp: Option<Rgb>,
    pub reverse: bool,
    pub bold: bool,
    pub italic: bool,
    pub underline: Option<Underline>,
    pub strikethrough: bool,
    pub overline: bool,
    /// 文字を薄く描く
    pub dim: bool,
    /// 文字を点滅させる
    pub blink: bool,
    /// このハイライトだけのフォント (nvim_set_hl の font。Neovim 0.13 以降)
    pub font: Option<String>,
    /// 隠す文字 (文字を描かない)
    pub conceal: bool,
    /// 透け具合 (0〜100)。100 のハイライトをカーソルに使うと、カーソルを描かない
    pub blend: Option<u8>,
    /// この範囲のリンク先 (extmark の url)
    pub url: Option<String>,
}

/// ハイライトの font の値 ('guifont' と同じ書き方) から、フォントの名前と、太字 (:b)・斜体 (:i) の指定を取り出す。
/// 大きさ (:h) は、桁の大きさが本文のフォントで決まるので使わない
pub fn parse_hl_font(s: &str) -> Option<(String, bool, bool)> {
    let first = s.split(',').next()?.trim();
    let mut parts = first.split(':');
    let name = parts.next()?.replace('_', " ").trim().to_string();
    let flags: Vec<&str> = parts.collect();
    (!name.is_empty()).then(|| (name, flags.contains(&"b"), flags.contains(&"i")))
}

#[derive(Clone, Debug)]
pub struct Cell {
    pub text: String,
    pub hl: u64,
}

impl Default for Cell {
    fn default() -> Self {
        Cell { text: " ".into(), hl: 0 }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ModeInfo {
    pub shape: String, // block / horizontal / vertical
    pub cell_percentage: u64,
    pub attr_id: u64,
    pub name: String,
    /// 点滅の時間 (ms): 動かしてから消え始めるまで・ついている時間・消えている時間。点滅しないなら None
    pub blink: Option<(u64, u64, u64)>,
}

/// カーソルの点滅の段階
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Blink {
    /// 点滅しない
    #[default]
    Still,
    /// 動かした直後。まだ消えない
    Wait,
    Shown,
    Hidden,
}

impl Blink {
    /// 点滅を最初からやり直す。(段階, 次に切り替えるまでの ms)
    pub fn start(times: Option<(u64, u64, u64)>) -> (Blink, Option<u64>) {
        match times {
            Some((wait, _, _)) => (Blink::Wait, Some(wait)),
            None => (Blink::Still, None),
        }
    }

    /// 時間が来たときの次の段階
    pub fn next(self, times: Option<(u64, u64, u64)>) -> (Blink, Option<u64>) {
        match (self, times) {
            (Blink::Still, _) | (_, None) => (Blink::Still, None),
            (Blink::Wait | Blink::Shown, Some((_, _, off))) => (Blink::Hidden, Some(off)),
            (Blink::Hidden, Some((_, on, _))) => (Blink::Shown, Some(on)),
        }
    }
}

pub struct Grid {
    pub cols: usize,
    pub rows: usize,
    pub cells: Vec<Vec<Cell>>,
    pub cursor: (usize, usize), // (row, col)
    pub hl: HashMap<u64, HlAttr>,
    pub default_fg: Rgb,
    pub default_bg: Rgb,
    pub default_sp: Rgb,
    pub modes: Vec<ModeInfo>,
    pub mode_idx: usize,
    pub mode_name: String,
    pub busy: bool,
    /// 'mouse' が、いまのモードで有効か (無効なら、ドラッグは画面の文字の選択にする)
    pub mouse_on: bool,
    /// nvim が、エラーの終了コードで終わると知らせてきた (:cquit)
    pub exit_status: Option<i32>,
    /// 点滅で消えているあいだ
    pub cursor_hidden: bool,
    /// 'mousehide': 文字を打っているあいだ、マウスのポインターを隠す
    pub mousehide: bool,
    /// 'mousemoveevent': マウスが動いたことを nvim に知らせる (<MouseMove>)
    pub mousemoveevent: bool,
    /// 'mousefocus': マウスを乗せた分割を、いまのウィンドウにする
    pub mousefocus: bool,
    /// nvim がベルを鳴らした (true なら 'visualbell' の、画面を光らせるベル)。受け取った側が None に戻す
    pub bell: Option<bool>,
    /// 'visualbell' で画面を光らせているあいだ
    pub flash: bool,
    pub title: Option<String>,
    /// ext_tabline: (タブページハンドル, 名前)。ハンドルは msgpack EXT なので Value のまま保持する
    pub tabs: Vec<(Value, String)>,
    pub curtab: Value,
    pub guifont: Option<String>,
    /// guifontwide (空なら本文のフォントのまま)
    pub guifontwide: String,
    /// linespace (px)
    pub linespace: i64,
    /// hl_group_set で知らされた Pmenu 系 (ポップアップメニュー) の属性 ID
    pub pmenu_hl: HashMap<String, u64>,
    /// hl_group_set で知らされた MsgSeparator (メッセージが画面を押し上げたときの区切り行) の属性 ID
    pub msgsep_hl: Option<u64>,
    /// 別の nvim に繋ぎ替える指示 (:restart / :connect)。GUI が取り出して処理する
    pub relink: Option<Relink>,
    /// ext_popupmenu: 補完メニュー (GUI が自前で描く)
    pub pum: Option<Pum>,
    /// 補完メニューの位置や大きさが変わった (GUI が nvim に知らせたら下ろす)
    pub pum_moved: bool,
    /// nvim が知らせてきた、補完している語の場所 (行, 桁)
    pub pum_anchor: (usize, usize),
    /// 補完メニューの候補の説明の窓 (nvim のフロート) がある場所 (行, 桁, 幅, 高さ)。GUI が浮き出しとして描き直す
    pub pum_info: Option<(usize, usize, usize, usize)>,
    /// 'pumheight' (補完メニューに一度に並べる数の上限。0 なら入るだけ)
    pub pum_height: usize,
    /// 'pumblend' (補完メニューの透け具合。0 は透けない、100 は背景が見えない)
    pub pum_blend: u8,
    /// nvim が :suspend を知らせた (GUI が窓を最小化したら下ろす)
    pub suspend: bool,
    /// 点滅する文字 (ハイライトの blink) が、いま消えているあいだか
    pub blink_off: bool,
    pub dirty: bool,
}

/// 補完メニューの 1 項目
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PumItem {
    pub word: String,
    pub kind: String,
    pub menu: String,
}

/// 補完メニュー。位置と大きさは文字のマス目で持つ (row・col は画面の左上から)
#[derive(Debug, Clone, PartialEq)]
pub struct Pum {
    pub items: Vec<PumItem>,
    /// 選ばれている項目。なければ -1
    pub selected: i64,
    /// 枠の左上と大きさ
    pub row: usize,
    pub col: usize,
    pub width: usize,
    pub height: usize,
    /// いちばん上に見えている項目
    pub top: usize,
    /// 語・種類・説明の列の幅
    pub widths: [usize; 3],
}

/// 補完メニューに一度に並べる項目の上限

/// 文字列が占める桁数のおおよそ (全角は 2 桁)
pub fn text_cells(s: &str) -> usize {
    s.chars()
        .map(|c| match c as u32 {
            0..=0x1f | 0x300..=0x36f | 0x200b..=0x200f | 0xfe00..=0xfe0f => 0,
            0x1100..=0x115f | 0x2e80..=0xa4cf | 0xac00..=0xd7a3 | 0xf900..=0xfaff | 0xfe30..=0xfe4f | 0xff00..=0xff60 | 0xffe0..=0xffe6 | 0x1f300..=0x1faff | 0x20000..=0x3fffd => 2,
            _ => 1,
        })
        .sum()
}

impl Pum {
    /// 項目と、nvim が知らせた基準の位置 (語の先頭の行と桁) から、枠の置き場所を決める。
    /// 下に入るだけの行があれば下、なければ広いほうに出す。いちばん下の行 (コマンドライン) には重ねない
    pub fn place(items: Vec<PumItem>, selected: i64, row: usize, col: usize, rows: usize, cols: usize, max: usize) -> Pum {
        let col_w = |f: fn(&PumItem) -> &str| items.iter().map(|i| text_cells(f(i))).max().unwrap_or(0);
        let widths = [col_w(|i| &i.word), col_w(|i| &i.kind), col_w(|i| &i.menu)];
        // 左右に 1 桁ずつの余白、列の間に 1 桁、右にスクロールバーの 1 桁
        let want = 2 + widths[0] + widths[1..].iter().filter(|w| **w > 0).map(|w| w + 1).sum::<usize>();
        // 'pumheight' が 0 なら、nvim と同じく入るだけ並べる
        let n = if max == 0 { items.len() } else { items.len().min(max) };
        let below = rows.saturating_sub(row + 2);
        let above = row;
        let (top_row, height) = if below >= n.min(5) || below >= above { (row + 1, n.min(below)) } else { (row - n.min(above), n.min(above)) };
        let width = (want + (items.len() > height) as usize).max(10).min(cols.max(1));
        // 語が打った文字と揃うよう、余白のぶん左から始める。右にはみ出すなら左へ寄せる
        let left = col.saturating_sub(1).min(cols.saturating_sub(width));
        let mut p = Pum { items, selected, row: top_row, col: left, width, height, top: 0, widths };
        p.reveal();
        p
    }

    /// 選ばれている項目が見えるよう、見えている範囲をずらす
    pub fn reveal(&mut self) {
        let last = self.items.len().saturating_sub(self.height);
        self.top = self.top.min(last);
        if self.selected >= 0 {
            let s = self.selected as usize;
            if s < self.top {
                self.top = s;
            } else if self.height > 0 && s >= self.top + self.height {
                self.top = s + 1 - self.height;
            }
        }
    }

    /// 見えている範囲を n 項目ずらす (ホイール)
    pub fn scroll(&mut self, n: i64) {
        let last = self.items.len().saturating_sub(self.height) as i64;
        self.top = (self.top as i64 + n).clamp(0, last) as usize;
    }

    /// (row, col) が枠の中なら、そこにある項目の番号
    pub fn item_at(&self, row: i64, col: i64) -> Option<usize> {
        let (r, c) = (row - self.row as i64, col - self.col as i64);
        ((0..self.height as i64).contains(&r) && (0..self.width as i64).contains(&c)).then(|| self.top + r as usize).filter(|i| *i < self.items.len())
    }
}

/// 繋ぎ替えの指示
#[derive(Debug, Clone, PartialEq)]
pub enum Relink {
    /// :restart。いまの nvim が終わったら addr へ。config は新しい接続に戻す設定 (nvim_chan_set。0.13 以降)
    Restart { addr: String, config: Option<Value> },
    /// :connect。すぐに addr へ
    Connect { addr: String },
}

impl Default for Grid {
    fn default() -> Self {
        Grid {
            cols: 0,
            rows: 0,
            cells: Vec::new(),
            cursor: (0, 0),
            hl: HashMap::new(),
            default_fg: Rgb(0),
            default_bg: Rgb(0),
            default_sp: Rgb(0),
            modes: Vec::new(),
            mode_idx: 0,
            mode_name: String::new(),
            busy: false,
            mouse_on: true,
            exit_status: None,
            cursor_hidden: false,
            mousehide: false,
            mousemoveevent: false,
            mousefocus: false,
            bell: None,
            flash: false,
            title: None,
            guifont: None,
            guifontwide: String::new(),
            linespace: 0,
            pmenu_hl: HashMap::new(),
            msgsep_hl: None,
            relink: None,
            pum: None,
            pum_info: None,
            pum_height: 0,
            pum_blend: 0,
            suspend: false,
            blink_off: false,
            pum_moved: false,
            pum_anchor: (0, 0),
            dirty: false,
            tabs: Vec::new(),
            curtab: Value::Nil,
        }
    }
}

impl Grid {
    pub fn new() -> Self {
        Grid {
            default_fg: Rgb(0xffffff),
            default_bg: Rgb(0x000000),
            default_sp: Rgb(0xff0000),
            ..Default::default()
        }
    }

    /// 別の nvim に繋ぎ替えたときの、まっさらなグリッド。
    /// フォントや色など GUI がもう反映しているものは残す (新しい nvim の値と違えば、変わったとして反映し直される)
    pub fn for_new_server(&self) -> Self {
        Grid {
            default_fg: self.default_fg,
            default_bg: self.default_bg,
            default_sp: self.default_sp,
            guifont: self.guifont.clone(),
            guifontwide: self.guifontwide.clone(),
            linespace: self.linespace,
            mode_name: self.mode_name.clone(),
            tabs: self.tabs.clone(),
            curtab: self.curtab.clone(),
            ..Grid::new()
        }
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        self.cols = cols;
        self.rows = rows;
        self.cells = vec![vec![Cell::default(); cols]; rows];
        self.dirty = true;
    }

    pub fn clear(&mut self) {
        for r in &mut self.cells {
            for c in r.iter_mut() {
                *c = Cell::default();
            }
        }
        self.dirty = true;
    }

    /// redraw 通知 1 回分 (イベント配列) を適用する。flush があれば true。
    pub fn apply_redraw(&mut self, events: &[Value]) -> bool {
        let mut flushed = false;
        for ev in events {
            let arr = match ev {
                Value::Array(a) => a,
                _ => continue,
            };
            let name = arr[0].as_str().unwrap_or("");
            for args in &arr[1..] {
                let a = match args {
                    Value::Array(a) => a,
                    _ => continue,
                };
                match name {
                    "grid_resize" => {
                        let cols = a[1].as_u64().unwrap_or(0) as usize;
                        let rows = a[2].as_u64().unwrap_or(0) as usize;
                        self.resize(cols, rows);
                    }
                    "default_colors_set" => {
                        self.default_fg = Rgb(a[0].as_u64().unwrap_or(0xffffff) as u32);
                        self.default_bg = Rgb(a[1].as_u64().unwrap_or(0) as u32);
                        self.default_sp = Rgb(a[2].as_u64().unwrap_or(0xff0000) as u32);
                        self.dirty = true;
                    }
                    "hl_attr_define" => {
                        let id = a[0].as_u64().unwrap_or(0);
                        let mut h = HlAttr::default();
                        if let Value::Map(m) = &a[1] {
                            let g = |k: &str| map_get(m, k).and_then(|v| v.as_u64()).map(|v| Rgb(v as u32));
                            let b = |k: &str| map_get(m, k).and_then(|v| v.as_bool()).unwrap_or(false);
                            h.fg = g("foreground");
                            h.bg = g("background");
                            h.sp = g("special");
                            // standout は、端末と同じく反転として見せる
                            h.reverse = b("reverse") != b("standout");
                            h.bold = b("bold");
                            h.italic = b("italic");
                            h.underline = [
                                ("undercurl", Underline::Curl),
                                ("underdouble", Underline::Double),
                                ("underdotted", Underline::Dotted),
                                ("underdashed", Underline::Dashed),
                                ("underline", Underline::Line),
                            ]
                            .into_iter()
                            .find_map(|(k, u)| b(k).then_some(u));
                            h.strikethrough = b("strikethrough");
                            h.overline = b("overline");
                            h.dim = b("dim");
                            h.blink = b("blink");
                            h.conceal = b("conceal");
                            h.blend = map_get(m, "blend").and_then(|v| v.as_u64()).map(|v| v.min(100) as u8);
                            h.url = map_get(m, "url").and_then(|v| v.as_str()).map(str::to_string);
                            if let Some((name, bold, italic)) = map_get(m, "font").and_then(|v| v.as_str()).and_then(parse_hl_font) {
                                h.font = Some(name);
                                h.bold |= bold;
                                h.italic |= italic;
                            }
                        }
                        self.hl.insert(id, h);
                    }
                    "grid_line" => {
                        let row = a[1].as_u64().unwrap_or(0) as usize;
                        let mut col = a[2].as_u64().unwrap_or(0) as usize;
                        if row >= self.rows {
                            continue;
                        }
                        let mut hl = 0u64;
                        if let Value::Array(cells) = &a[3] {
                            for c in cells {
                                let c = match c {
                                    Value::Array(c) => c,
                                    _ => continue,
                                };
                                let text = c[0].as_str().unwrap_or("").to_string();
                                if c.len() >= 2 {
                                    hl = c[1].as_u64().unwrap_or(0);
                                }
                                let repeat = if c.len() >= 3 { c[2].as_u64().unwrap_or(1) } else { 1 };
                                for _ in 0..repeat {
                                    if col < self.cols {
                                        self.cells[row][col] = Cell { text: text.clone(), hl };
                                    }
                                    col += 1;
                                }
                            }
                        }
                        self.dirty = true;
                    }
                    "grid_clear" => self.clear(),
                    "grid_cursor_goto" => {
                        let row = a[1].as_u64().unwrap_or(0) as usize;
                        let col = a[2].as_u64().unwrap_or(0) as usize;
                        self.cursor = (row, col);
                        self.dirty = true;
                    }
                    "grid_scroll" => {
                        let top = a[1].as_u64().unwrap_or(0) as usize;
                        let bot = a[2].as_u64().unwrap_or(0) as usize;
                        let left = a[3].as_u64().unwrap_or(0) as usize;
                        let right = a[4].as_u64().unwrap_or(0) as usize;
                        let rows = a[5].as_i64().unwrap_or(0);
                        self.scroll(top, bot, left, right, rows);
                    }
                    "mode_info_set" => {
                        self.modes.clear();
                        if let Value::Array(list) = &a[1] {
                            for m in list {
                                let mut mi = ModeInfo::default();
                                if let Value::Map(m) = m {
                                    mi.shape = map_get(m, "cursor_shape").and_then(|v| v.as_str()).unwrap_or("block").to_string();
                                    mi.cell_percentage = map_get(m, "cell_percentage").and_then(|v| v.as_u64()).unwrap_or(100);
                                    mi.attr_id = map_get(m, "attr_id").and_then(|v| v.as_u64()).unwrap_or(0);
                                    mi.name = map_get(m, "name").and_then(|v| v.as_str()).unwrap_or("").to_string();
                                    // 'guicursor' と同じく、どれか 1 つでも 0 なら点滅しない
                                    let ms = |k: &str| map_get(m, k).and_then(|v| v.as_u64()).filter(|v| *v > 0);
                                    mi.blink = ms("blinkwait").zip(ms("blinkon")).zip(ms("blinkoff")).map(|((w, on), off)| (w, on, off));
                                }
                                self.modes.push(mi);
                            }
                        }
                    }
                    "mode_change" => {
                        self.mode_name = a[0].as_str().unwrap_or("").to_string();
                        self.mode_idx = a[1].as_u64().unwrap_or(0) as usize;
                        self.dirty = true;
                    }
                    "busy_start" => self.busy = true,
                    "mouse_on" => self.mouse_on = true,
                    "mouse_off" => self.mouse_on = false,
                    "error_exit" => self.exit_status = a.first().and_then(|v| v.as_i64()).map(|v| v as i32),
                    "busy_stop" => self.busy = false,
                    "set_title" => self.title = Some(a[0].as_str().unwrap_or("").to_string()),
                    "option_set" => {
                        if a[0].as_str() == Some("guifont") {
                            let f = a[1].as_str().unwrap_or("").to_string();
                            if !f.is_empty() {
                                self.guifont = Some(f);
                            }
                        } else if a[0].as_str() == Some("guifontwide") {
                            self.guifontwide = a[1].as_str().unwrap_or("").to_string();
                        } else if a[0].as_str() == Some("linespace") {
                            self.linespace = a[1].as_i64().unwrap_or(0);
                        } else if a[0].as_str() == Some("mousefocus") {
                            self.mousefocus = a[1].as_bool().unwrap_or(false);
                        } else if a[0].as_str() == Some("mousemoveevent") {
                            self.mousemoveevent = a[1].as_bool().unwrap_or(false);
                        } else if a[0].as_str() == Some("pumblend") {
                            self.pum_blend = a[1].as_i64().unwrap_or(0).clamp(0, 100) as u8;
                            self.dirty = true;
                        } else if a[0].as_str() == Some("mousehide") {
                            self.mousehide = a[1].as_bool().unwrap_or(false);
                        }
                    }
                    "tabline_update" => {
                        self.curtab = a[0].clone();
                        self.tabs.clear();
                        if let Value::Array(list) = &a[1] {
                            for t in list {
                                if let Value::Map(m) = t {
                                    let handle = map_get(m, "tab").cloned().unwrap_or(Value::Nil);
                                    let name = map_get(m, "name").and_then(|v| v.as_str()).unwrap_or("").to_string();
                                    self.tabs.push((handle, name));
                                }
                            }
                        }
                        self.dirty = true;
                    }
                    "popupmenu_show" => {
                        let text = |v: &Value, i: usize| v.as_array().and_then(|f| f.get(i)).and_then(|s| s.as_str()).unwrap_or("").to_string();
                        let items = a.first().and_then(|v| v.as_array()).map(|l| l.iter().map(|v| PumItem { word: text(v, 0), kind: text(v, 1), menu: text(v, 2) }).collect()).unwrap_or_default();
                        let at = |i: usize| a.get(i).and_then(|v| v.as_i64()).unwrap_or(0).max(0) as usize;
                        let selected = a.get(1).and_then(|v| v.as_i64()).unwrap_or(-1);
                        self.pum_anchor = (at(2), at(3));
                        self.pum = Some(Pum::place(items, selected, at(2), at(3), self.rows, self.cols, self.pum_height));
                        self.pum_moved = true;
                        self.dirty = true;
                    }
                    "popupmenu_select" => {
                        if let Some(p) = &mut self.pum {
                            p.selected = a.first().and_then(|v| v.as_i64()).unwrap_or(-1);
                            p.reveal();
                            self.dirty = true;
                        }
                    }
                    "popupmenu_hide" => {
                        self.pum = None;
                        self.pum_info = None;
                        self.dirty = true;
                    }
                    "hl_group_set" => {
                        let name = a[0].as_str().unwrap_or("");
                        if name.starts_with("Pmenu") {
                            self.pmenu_hl.insert(name.to_string(), a[1].as_u64().unwrap_or(0));
                        } else if name == "MsgSeparator" {
                            self.msgsep_hl = a[1].as_u64();
                        }
                    }
                    "restart" => {
                        if let Some(addr) = a.first().and_then(|v| v.as_str()) {
                            let config = a.get(1).filter(|v| v.is_map()).cloned();
                            self.relink = Some(Relink::Restart { addr: addr.to_string(), config });
                        }
                    }
                    "connect" => {
                        if let Some(addr) = a.first().and_then(|v| v.as_str()) {
                            self.relink = Some(Relink::Connect { addr: addr.to_string() });
                        }
                    }
                    "bell" => self.bell = Some(false),
                    "suspend" => self.suspend = true,
                    "visual_bell" => self.bell = Some(true),
                    "flush" => flushed = true,
                    _ => {}
                }
            }
        }
        flushed
    }

    fn scroll(&mut self, top: usize, bot: usize, left: usize, right: usize, rows: i64) {
        let bot = bot.min(self.rows);
        let right = right.min(self.cols);
        if rows > 0 {
            let n = rows as usize;
            for r in top..bot {
                let src = r + n;
                for c in left..right {
                    self.cells[r][c] = if src < bot { self.cells[src][c].clone() } else { Cell::default() };
                }
            }
        } else if rows < 0 {
            let n = (-rows) as usize;
            for r in (top..bot).rev() {
                for c in left..right {
                    self.cells[r][c] = if r >= top + n { self.cells[r - n][c].clone() } else { Cell::default() };
                }
            }
        }
        self.dirty = true;
    }

    /// 補完している語の行が動いた (プレビューウィンドウが開いたなど)。nvim は知らせ直さないので、メニューを置き直す
    pub fn move_pum(&mut self, row: usize) {
        if row == self.pum_anchor.0 {
            return;
        }
        if let Some(old) = self.pum.take() {
            self.pum_anchor.0 = row;
            let mut p = Pum::place(old.items, old.selected, row, self.pum_anchor.1, self.rows, self.cols, self.pum_height);
            p.reveal();
            self.pum = Some(p);
            self.pum_moved = true;
            self.dirty = true;
        }
    }

    /// (行, 桁) の文字に付いているリンク先。開くのは http と https だけ
    /// 候補の説明の枠 (メニューの手前に描く) の上か
    pub fn on_pum_info(&self, row: i64, col: i64) -> bool {
        self.pum.is_some() && self.pum_info.is_some_and(|(r, c, w, h)| (r as i64..(r + h) as i64).contains(&row) && (c as i64..(c + w) as i64).contains(&col))
    }

    /// 自前で描いた補完メニューの、その位置の項目。候補の説明の枠が手前に重なっているところは、項目として扱わない
    pub fn pum_item_at(&self, row: i64, col: i64) -> Option<usize> {
        if self.on_pum_info(row, col) {
            return None;
        }
        self.pum.as_ref().and_then(|p| p.item_at(row, col))
    }

    pub fn url_at(&self, row: i64, col: i64) -> Option<&str> {
        let cell = self.cells.get(usize::try_from(row).ok()?)?.get(usize::try_from(col).ok()?)?;
        self.hl.get(&cell.hl)?.url.as_deref().filter(|u| u.starts_with("https://") || u.starts_with("http://"))
    }

    /// 画面に、点滅する文字 (ハイライトの blink) があるか
    pub fn has_blink_text(&self) -> bool {
        self.hl.values().any(|h| h.blink) && self.cells.iter().flatten().any(|c| c.hl != 0 && self.hl.get(&c.hl).is_some_and(|h| h.blink))
    }

    pub fn attr(&self, id: u64) -> HlAttr {
        self.hl.get(&id).cloned().unwrap_or_default()
    }

    /// 実際の描画色 (fg, bg, sp, 属性) を返す。sp は指定がなければ文字の色 (反転後)。
    pub fn colors(&self, id: u64) -> (Rgb, Rgb, Rgb, HlAttr) {
        let a = self.attr(id);
        let mut fg = a.fg.unwrap_or(self.default_fg);
        let mut bg = a.bg.unwrap_or(self.default_bg);
        if a.reverse {
            std::mem::swap(&mut fg, &mut bg);
        }
        if a.dim {
            // 文字の色を、背景との中ほどまで寄せる
            let mix = |s: u32| (((fg.0 >> s) & 0xff) + ((bg.0 >> s) & 0xff)) / 2;
            fg = Rgb(mix(16) << 16 | mix(8) << 8 | mix(0));
        }
        let sp = a.sp.unwrap_or(fg);
        if a.conceal || (a.blink && self.blink_off) {
            // 隠す文字と、点滅の「消えている」あいだ。文字だけを消し、下線などは残す
            fg = bg;
        }
        (fg, bg, sp, a)
    }

    /// Pmenu 系のハイライトの色 (前景, 背景)。その名前を知らされていなければ None
    /// 補完メニューの背景の濃さ (1 で透けない)。選んだ行は、PmenuSel が blend を決めていればそれに従う
    pub fn pum_alpha(&self, selected: bool) -> f32 {
        let own = selected.then(|| self.pmenu_hl.get("PmenuSel").and_then(|id| self.attr(*id).blend)).flatten();
        1.0 - own.unwrap_or(self.pum_blend) as f32 / 100.0
    }

    pub fn pmenu_colors(&self, name: &str) -> Option<(Rgb, Rgb)> {
        let (fg, bg, ..) = self.colors(*self.pmenu_hl.get(name)?);
        Some((fg, bg))
    }

    /// (row, col) のセルがポップアップメニュー (右クリックメニュー・補完候補) の一部か。
    pub fn is_pmenu(&self, row: i64, col: i64) -> bool {
        if self.pum.as_ref().is_some_and(|p| p.item_at(row, col).is_some()) {
            return true;
        }
        if row < 0 || col < 0 {
            return false;
        }
        let Some(c) = self.cells.get(row as usize).and_then(|r| r.get(col as usize)) else { return false };
        c.hl != 0 && self.pmenu_hl.values().any(|&id| id == c.hl)
    }

    /// 複数行のメッセージ (エラーや :echo) が画面を押し上げているとき、その区切り行。なければ None。
    /// この行から下はメッセージで、ウィンドウの中身ではない (スクロールバーや分割の線を重ねてはいけない)。
    /// 区切り行は端から端まで MsgSeparator の属性で、同じ文字 (fillchars の msgsep) が並ぶ。
    /// MsgSeparator は StatusLine と同じ属性 ID になることがあるので、ステータス行を取り違えないよう
    /// in_window (その行がウィンドウの本文の行か) で絞る
    pub fn msg_sep_row(&self, in_window: impl Fn(i64) -> bool) -> Option<i64> {
        let id = self.msgsep_hl?;
        self.cells.iter().enumerate().find_map(|(r, row)| {
            let first = row.first()?;
            let all = first.hl == id && row.iter().all(|c| c.hl == id && c.text == first.text);
            (all && in_window(r as i64)).then_some(r as i64)
        })
    }

    pub fn current_mode(&self) -> Option<&ModeInfo> {
        self.modes.get(self.mode_idx)
    }
}

/// 文字を打ち込むモードか (mode_change のモード名。'guicursor' の名前と同じ)。
/// 挿入・置換・コマンドライン (: / ? input() など)・ターミナルと、挿入中の対応括弧表示
pub fn is_input_mode(name: &str) -> bool {
    matches!(name, "insert" | "replace" | "cmdline_normal" | "cmdline_insert" | "cmdline_replace" | "showmatch" | "terminal")
}

/// モードが before から after に変わったとき、IME を切るべきか
/// (打ち込むモードを抜けて、ノーマル・ビジュアルなどのキーをコマンドとして読むモードに入った)。
/// 起動直後 (before が空) は切らない
pub fn leaves_input_mode(before: &str, after: &str) -> bool {
    is_input_mode(before) && !after.is_empty() && !is_input_mode(after)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(name: &str, args: Vec<Value>) -> Value {
        Value::Array(vec![Value::from(name), Value::Array(args)])
    }

    #[test]
    fn mousehide_follows_the_option() {
        let mut g = Grid::new();
        assert!(!g.mousehide);
        g.apply_redraw(&[ev("option_set", vec![Value::from("mousehide"), Value::from(true)])]);
        assert!(g.mousehide);
        g.apply_redraw(&[ev("option_set", vec![Value::from("mousehide"), Value::from(false)])]);
        assert!(!g.mousehide);
        g.apply_redraw(&[ev("option_set", vec![Value::from("mousemoveevent"), Value::from(true)])]);
        assert!(g.mousemoveevent);
        // 'pumblend' は、補完メニューの背景の濃さになる
        assert_eq!(g.pum_alpha(false), 1.0);
        g.apply_redraw(&[ev("option_set", vec![Value::from("pumblend"), Value::from(30)])]);
        assert_eq!((g.pum_alpha(false), g.pum_alpha(true)), (0.7, 0.7));
    }

    fn pum_item(w: &str, k: &str, m: &str) -> Value {
        Value::Array(vec![Value::from(w), Value::from(k), Value::from(m), Value::from("")])
    }

    fn pum_show(n: usize, selected: i64, row: i64, col: i64) -> Value {
        let items: Vec<Value> = (0..n).map(|i| pum_item(&format!("word{i}"), "f", "説明")).collect();
        ev("popupmenu_show", vec![Value::Array(items), Value::from(selected), Value::from(row), Value::from(col), Value::from(1)])
    }

    /// 候補の説明の枠は、メニューの手前に重なることがある。その上は、裏の候補として扱わない
    #[test]
    fn description_over_the_menu_hides_the_items_behind_it() {
        let mut g = Grid::new();
        g.apply_redraw(&[ev("grid_resize", vec![Value::from(1), Value::from(80), Value::from(24)])]);
        g.apply_redraw(&[pum_show(5, -1, 3, 10)]);
        let p = g.pum.clone().unwrap();
        let (row, col) = (p.row as i64, p.col as i64);
        assert_eq!(g.pum_item_at(row, col), Some(0));
        // 説明の枠が、メニューの右半分に重なった
        g.pum_info = Some((p.row, p.col + p.width / 2, p.width, 3));
        let right = col + p.width as i64 - 1;
        assert!(g.on_pum_info(row, right));
        assert_eq!((g.pum_item_at(row, col), g.pum_item_at(row, right), p.item_at(row, right)), (Some(0), None, Some(0)));
        // 枠の外 (下の行) は、今までどおり候補
        assert_eq!(g.pum_item_at(row + 3, right), Some(3));
        // メニューが消えたら、枠の上でもない
        g.pum = None;
        assert!(!g.on_pum_info(row, right));
    }

    #[test]
    fn popupmenu_goes_below_the_word_and_follows_the_selection() {
        let mut g = Grid::new();
        g.apply_redraw(&[ev("grid_resize", vec![Value::from(1), Value::from(80), Value::from(24)])]);
        g.apply_redraw(&[pum_show(30, -1, 3, 10)]);
        let p = g.pum.clone().unwrap();
        // 'pumheight' が 0 なら、下に入るだけ (24 行のうち、語の行より下で、いちばん下の行を除く 19 行)
        assert_eq!((p.row, p.col, p.height, p.top), (4, 9, 19, 0));
        g.pum_height = 5;
        g.apply_redraw(&[pum_show(30, -1, 3, 10)]);
        assert_eq!(g.pum.as_ref().unwrap().height, 5);
        // 以降は 15 項目までで確かめる
        g.pum_height = 15;
        g.apply_redraw(&[pum_show(30, -1, 3, 10)]);
        // 語 6 桁 (word10 など)・種類 1 桁・説明 4 桁 (全角 2 文字) と、余白・列の間・スクロールバー
        assert_eq!((p.widths, p.width), ([6, 1, 4], 2 + 6 + 2 + 5 + 1));
        assert!(g.pum_moved);
        // 語の行が動いたら、同じ中身のまま置き直す
        let before = g.pum.clone();
        g.move_pum(6);
        assert_eq!((g.pum.as_ref().unwrap().row, g.pum.as_ref().unwrap().col, g.pum.as_ref().unwrap().items.len()), (7, 9, 30));
        g.move_pum(3);
        assert_eq!(g.pum, before);
        assert_eq!(p.item_at(4, 9), Some(0));
        assert_eq!(p.item_at(3, 9), None);
        assert!(g.is_pmenu(5, 12) && !g.is_pmenu(5, 40));

        g.apply_redraw(&[ev("popupmenu_select", vec![Value::from(20)])]);
        let p = g.pum.clone().unwrap();
        assert_eq!((p.selected, p.top), (20, 6), "選んだ項目がいちばん下に見える");
        assert_eq!(p.item_at(4, 9), Some(6));
        g.apply_redraw(&[ev("popupmenu_select", vec![Value::from(2)])]);
        assert_eq!(g.pum.as_ref().unwrap().top, 2);

        g.apply_redraw(&[ev("popupmenu_hide", vec![])]);
        assert!(g.pum.is_none());
    }

    #[test]
    fn popupmenu_goes_above_when_there_is_no_room_below() {
        let mut g = Grid::new();
        g.apply_redraw(&[ev("grid_resize", vec![Value::from(1), Value::from(40), Value::from(24)])]);
        // いちばん下の行 (コマンドライン) から出るメニュー
        g.apply_redraw(&[pum_show(8, 0, 23, 1)]);
        let p = g.pum.clone().unwrap();
        assert_eq!((p.row, p.height), (15, 8));
        // 右端に近いときは、枠が画面に収まるよう左へ寄せる
        g.apply_redraw(&[pum_show(3, 0, 2, 39)]);
        let p = g.pum.clone().unwrap();
        assert_eq!(p.col + p.width, 40);
        // ホイールでずらしても、範囲の外へは出ない
        let mut p = Pum::place((0..20).map(|_| PumItem::default()).collect(), -1, 0, 0, 12, 40, 0);
        p.scroll(100);
        assert_eq!(p.top, 20 - p.height);
        p.scroll(-100);
        assert_eq!(p.top, 0);
    }

    #[test]
    fn bells_are_told_apart() {
        let mut g = Grid::new();
        g.apply_redraw(&[ev("bell", vec![])]);
        assert_eq!(g.bell.take(), Some(false));
        g.apply_redraw(&[ev("visual_bell", vec![])]);
        assert_eq!(g.bell.take(), Some(true));
        g.apply_redraw(&[ev("flush", vec![])]);
        assert_eq!(g.bell, None);
    }

    #[test]
    fn blink_goes_wait_hidden_shown() {
        let t = Some((700, 400, 250));
        assert_eq!(Blink::start(t), (Blink::Wait, Some(700)));
        assert_eq!(Blink::Wait.next(t), (Blink::Hidden, Some(250)));
        assert_eq!(Blink::Hidden.next(t), (Blink::Shown, Some(400)));
        assert_eq!(Blink::Shown.next(t), (Blink::Hidden, Some(250)));
        // 点滅しないモードに変わったら止まる
        assert_eq!(Blink::start(None), (Blink::Still, None));
        assert_eq!(Blink::Hidden.next(None), (Blink::Still, None));
        assert_eq!(Blink::Still.next(t), (Blink::Still, None));
    }

    #[test]
    fn blink_times_come_from_mode_info() {
        let mode = |pairs: &[(&str, u64)]| Value::Map(pairs.iter().map(|(k, v)| (Value::from(*k), Value::from(*v))).collect());
        let mut g = Grid::new();
        g.apply_redraw(&[ev(
            "mode_info_set",
            vec![
                Value::from(true),
                Value::Array(vec![
                    mode(&[("blinkwait", 700), ("blinkon", 400), ("blinkoff", 250)]),
                    // どれか 1 つでも 0 なら点滅しない
                    mode(&[("blinkwait", 700), ("blinkon", 0), ("blinkoff", 250)]),
                    mode(&[]),
                ]),
            ],
        )]);
        assert_eq!(g.modes.iter().map(|m| m.blink).collect::<Vec<_>>(), [Some((700, 400, 250)), None, None]);
    }

    #[test]
    fn ime_is_closed_only_when_leaving_input_modes() {
        // 挿入・コマンドライン・ターミナルからノーマル・ビジュアルなどへ
        for before in ["insert", "replace", "cmdline_normal", "cmdline_insert", "showmatch", "terminal"] {
            for after in ["normal", "visual", "visual_select", "operator", "more"] {
                assert!(leaves_input_mode(before, after), "{before} -> {after}");
            }
        }
        // 打ち込むモードどうしの行き来や、ノーマル側どうしでは切らない
        assert!(!leaves_input_mode("insert", "cmdline_insert"));
        assert!(!leaves_input_mode("cmdline_normal", "insert"));
        assert!(!leaves_input_mode("insert", "showmatch"));
        assert!(!leaves_input_mode("normal", "visual"));
        assert!(!leaves_input_mode("normal", "insert"));
        assert!(!leaves_input_mode("", "normal"));
        assert!(!leaves_input_mode("insert", ""));
    }

    #[test]
    fn underline_kinds_and_their_color() {
        let mut g = Grid::new();
        let def = |id: u64, attrs: &[(&str, Value)]| {
            let m = attrs.iter().map(|(k, v)| (Value::from(*k), v.clone())).collect();
            ev("hl_attr_define", vec![Value::from(id), Value::Map(m)])
        };
        let on = Value::from(true);
        let kinds = [
            ("underline", Underline::Line),
            ("undercurl", Underline::Curl),
            ("underdouble", Underline::Double),
            ("underdotted", Underline::Dotted),
            ("underdashed", Underline::Dashed),
        ];
        for (i, (name, kind)) in kinds.into_iter().enumerate() {
            let id = i as u64 + 1;
            g.apply_redraw(&[def(id, &[(name, on.clone()), ("foreground", Value::from(0x112233)), ("special", Value::from(0xff0000))])]);
            let (fg, _, sp, a) = g.colors(id);
            assert_eq!((a.underline, fg, sp), (Some(kind), Rgb(0x112233), Rgb(0xff0000)), "{name}");
        }
        // 色の指定がなければ文字の色。反転していれば反転後の文字の色 (背景に紛れない)
        g.apply_redraw(&[
            def(10, &[("underline", on.clone()), ("foreground", Value::from(1)), ("background", Value::from(2))]),
            def(11, &[("underline", on.clone()), ("reverse", on.clone()), ("foreground", Value::from(1)), ("background", Value::from(2))]),
            def(12, &[("bold", on.clone())]),
            def(13, &[("standout", on.clone()), ("foreground", Value::from(1)), ("background", Value::from(2))]),
            def(14, &[("dim", on.clone()), ("overline", on), ("foreground", Value::from(0xffffff)), ("background", Value::from(0x000000))]),
        ]);
        // conceal は文字を消す。url は http と https だけを返す
        g.apply_redraw(&[def(18, &[("conceal", Value::from(true)), ("foreground", Value::from(0xffffff)), ("background", Value::from(0x112233))]), def(19, &[("url", Value::from("https://example.com/a")), ("blend", Value::from(100))]), def(20, &[("url", Value::from("file:///c:/x"))])]);
        assert_eq!(g.colors(18).0, Rgb(0x112233));
        assert_eq!((g.attr(19).blend, g.attr(19).url.as_deref()), (Some(100), Some("https://example.com/a")));
        g.apply_redraw(&[ev("grid_resize", vec![Value::from(1), Value::from(10), Value::from(3)])]);
        g.cells[0][0].hl = 19;
        g.cells[0][1].hl = 20;
        assert_eq!((g.url_at(0, 0), g.url_at(0, 1), g.url_at(0, 2), g.url_at(-1, 0)), (Some("https://example.com/a"), None, None, None));
        // font は名前だけを取り出し、:b と :i は太字・斜体にする
        g.apply_redraw(&[def(16, &[("font", Value::from("Courier_New:h10:b"))]), def(17, &[("font", Value::from("Times New Roman,Consolas"))])]);
        assert_eq!((g.attr(16).font.as_deref(), g.attr(16).bold, g.attr(16).italic), (Some("Courier New"), true, false));
        assert_eq!((g.attr(17).font.as_deref(), g.attr(17).bold), (Some("Times New Roman"), false));
        // blink は、消えているあいだだけ文字の色が背景と同じになる
        g.apply_redraw(&[def(15, &[("blink", Value::from(true)), ("foreground", Value::from(0xffffff)), ("background", Value::from(0x000000))])]);
        assert_eq!(g.colors(15).0, Rgb(0xffffff));
        g.blink_off = true;
        assert_eq!((g.colors(15).0, g.colors(15).2), (Rgb(0x000000), Rgb(0xffffff)));
        g.blink_off = false;
        // standout は反転、dim は文字の色を背景に寄せる
        assert_eq!((g.colors(13).0, g.colors(13).1), (Rgb(2), Rgb(1)));
        assert_eq!((g.colors(14).0, g.colors(14).3.overline), (Rgb(0x7f7f7f), true));
        assert_eq!(g.colors(10).2, Rgb(1));
        assert_eq!(g.colors(11).2, Rgb(2));
        assert_eq!(g.colors(12).3.underline, None);
    }

    #[test]
    fn restart_and_connect_events_ask_for_relink() {
        let mut g = Grid::new();
        // 0.12: アドレスだけ
        g.apply_redraw(&[ev("restart", vec![Value::from("pipe1")])]);
        assert_eq!(g.relink.take(), Some(Relink::Restart { addr: "pipe1".into(), config: None }));
        // 0.13: 接続の設定が付く
        let cfg = Value::Map(vec![(Value::from("detach"), Value::from(false))]);
        g.apply_redraw(&[ev("restart", vec![Value::from("pipe2"), cfg.clone()])]);
        assert_eq!(g.relink.take(), Some(Relink::Restart { addr: "pipe2".into(), config: Some(cfg) }));
        g.apply_redraw(&[ev("connect", vec![Value::from("127.0.0.1:6666")])]);
        assert_eq!(g.relink.take(), Some(Relink::Connect { addr: "127.0.0.1:6666".into() }));
        // 壊れた引数は無視する
        g.apply_redraw(&[ev("restart", vec![]), ev("connect", vec![Value::from(1)])]);
        assert_eq!(g.relink, None);
    }

    #[test]
    fn grid_for_new_server_keeps_only_what_the_gui_already_applied() {
        let mut g = Grid::new();
        g.resize(4, 2);
        g.guifont = Some("Consolas:h11".into());
        g.linespace = 3;
        g.default_bg = Rgb(0x112233);
        g.hl.insert(5, HlAttr::default());
        g.busy = true;
        let n = g.for_new_server();
        assert_eq!((n.guifont.as_deref(), n.linespace, n.default_bg), (Some("Consolas:h11"), 3, Rgb(0x112233)));
        assert!(n.cells.is_empty() && n.hl.is_empty() && !n.busy);
    }

    #[test]
    fn msg_sep_row_is_found_only_inside_a_window() {
        let mut g = Grid::default();
        g.resize(4, 6);
        // 行 4: ステータス行 (MsgSeparator と同じ属性 ID、文字あり)。行 2: 区切り行 (同じ文字が端から端まで)
        g.apply_redraw(&[
            ev("hl_group_set", vec![Value::from("MsgSeparator"), Value::from(41)]),
            ev("grid_line", vec![Value::from(1), Value::from(4), Value::from(0), Value::Array(vec![Value::Array(vec![Value::from("a"), Value::from(41)]), Value::Array(vec![Value::from(" "), Value::from(41), Value::from(3)])]), Value::from(false)]),
        ]);
        let in_win = |r: i64| r < 4;
        assert_eq!(g.msg_sep_row(in_win), None);
        g.apply_redraw(&[ev("grid_line", vec![Value::from(1), Value::from(2), Value::from(0), Value::Array(vec![Value::Array(vec![Value::from(" "), Value::from(41), Value::from(4)])]), Value::from(false)])]);
        assert_eq!(g.msg_sep_row(in_win), Some(2));
        // ウィンドウの本文でない行 (ステータス行が空のときなど) は区切りと見なさない
        assert_eq!(g.msg_sep_row(|r| r < 2), None);
    }

    #[test]
    fn pmenu_cells_are_recognized_from_hl_group_set() {
        let mut g = Grid::new();
        g.resize(4, 2);
        g.apply_redraw(&[
            ev("hl_group_set", vec![Value::from("Pmenu"), Value::from(7)]),
            ev("hl_group_set", vec![Value::from("PmenuSel"), Value::from(8)]),
            ev("hl_group_set", vec![Value::from("Normal"), Value::from(9)]),
            ev(
                "grid_line",
                vec![
                    Value::from(1),
                    Value::from(0),
                    Value::from(0),
                    Value::Array(vec![
                        Value::Array(vec![Value::from("a"), Value::from(7)]),
                        Value::Array(vec![Value::from("b"), Value::from(8)]),
                        Value::Array(vec![Value::from("c"), Value::from(9)]),
                    ]),
                ],
            ),
        ]);
        assert!(g.is_pmenu(0, 0));
        assert!(g.is_pmenu(0, 1));
        assert!(!g.is_pmenu(0, 2)); // Normal
        assert!(!g.is_pmenu(0, 3)); // hl 0
        assert!(!g.is_pmenu(1, 0));
        assert!(!g.is_pmenu(-1, 0));
        assert!(!g.is_pmenu(5, 5));
    }
}
