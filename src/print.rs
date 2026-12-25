//! 印刷 (:WingnvimPrint)。nvim から消えた :hardcopy の代わり。
//! nvim 側の Lua が色付きの行を作り、ここで用紙に並べて (折り返し・行番号・ヘッダー) GDI で刷る。

use rmpv::Value;
use std::collections::HashMap;
use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::Xps::{AbortDoc, EndDoc, EndPage, StartDocW, StartPage, DOCINFOW};
use windows::Win32::UI::Controls::Dialogs::*;

/// 印刷の文字の大きさの既定 (pt)。画面より小さめ (:hardcopy の既定も 10pt だった)
pub const DEFAULT_PT: f32 = 10.0;
/// 余白 (mm)
const MARGIN_MM: f32 = 15.0;
pub const BOLD: u8 = 1;
pub const ITALIC: u8 = 2;

/// 同じ色・同じ書体が続く部分
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub text: String,
    /// 文字の色 (0xRRGGBB)。None は既定 (黒)
    pub rgb: Option<u32>,
    pub flags: u8,
}

pub struct Job {
    /// ヘッダーとスプーラーに出す名前
    pub title: String,
    pub font: String,
    pub wide_font: Option<String>,
    pub pt: f32,
    /// 行番号を付けるか
    pub number: bool,
    /// lines[0] の行番号
    pub first_line: usize,
    pub tabstop: usize,
    pub lines: Vec<Vec<Run>>,
}

impl Job {
    /// nvimgui_print の引数: [名前, 行番号を付けるか, 最初の行番号, tabstop, 行の列]。
    /// 行は [文字列, 色 (-1 は既定), 書体, 文字列, 色, 書体, ...]
    pub fn from_args(args: &[Value], font: String, wide_font: Option<String>, pt: f32) -> Job {
        let text = |v: &Value| match v {
            // 壊れた UTF-8 も落とさない
            Value::String(s) => String::from_utf8_lossy(s.as_bytes()).into_owned(),
            _ => String::new(),
        };
        let lines = args.get(4).and_then(|v| v.as_array()).map(|a| a.as_slice()).unwrap_or_default();
        Job {
            title: args.first().map(text).unwrap_or_default(),
            font,
            wide_font,
            pt,
            number: args.get(1).and_then(|v| v.as_bool()).unwrap_or(false),
            first_line: args.get(2).and_then(|v| v.as_u64()).unwrap_or(1) as usize,
            tabstop: args.get(3).and_then(|v| v.as_u64()).unwrap_or(8).clamp(1, 64) as usize,
            lines: lines
                .iter()
                .map(|l| {
                    let parts = l.as_array().map(|a| a.as_slice()).unwrap_or_default();
                    parts
                        .chunks(3)
                        .map(|c| Run {
                            text: text(&c[0]),
                            rgb: c.get(1).and_then(|v| v.as_i64()).filter(|&v| v >= 0).map(|v| v as u32 & 0xff_ffff),
                            flags: c.get(2).and_then(|v| v.as_u64()).unwrap_or(0) as u8,
                        })
                        .collect()
                })
                .collect(),
        }
    }
}

/// 用紙の上の 1 文字。w は桁数 (0: 前の字に重ねる、1、2)
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cell {
    pub ch: char,
    pub w: u8,
    pub rgb: Option<u32>,
    pub flags: u8,
}

/// 用紙の 1 行。lnum は行番号 (折り返した続きは None)
#[derive(Debug, PartialEq)]
pub struct Row {
    pub lnum: Option<usize>,
    pub cells: Vec<Cell>,
}

/// 行番号の欄の桁数 (番号と本文のあいだの 1 桁を含む)。付けないなら 0
pub fn gutter(job: &Job) -> usize {
    if !job.number {
        return 0;
    }
    let last = job.first_line + job.lines.len().saturating_sub(1);
    last.to_string().len().max(3) + 1
}

/// 行を cols 桁で折り返して、用紙の行にする。タブは tabstop に合わせて空白にし、
/// 制御文字は ^A の形にする。width は文字の桁数 (0〜2) を返す
pub fn layout(job: &Job, cols: usize, width: &mut dyn FnMut(char) -> u8) -> Vec<Row> {
    let cols = cols.max(2);
    let mut rows = Vec::new();
    for (i, line) in job.lines.iter().enumerate() {
        let mut row = Row { lnum: Some(job.first_line + i), cells: Vec::new() };
        // col: 行の先頭からの桁 (タブ用)、used: いまの用紙の行で使った桁
        let (mut col, mut used) = (0usize, 0usize);
        for run in line {
            for ch in run.text.chars() {
                // 置く文字 (2 つまで) と桁数
                let (a, b, w) = if ch == '\t' {
                    (' ', None, 1)
                } else if (ch as u32) < 0x20 || ch as u32 == 0x7f {
                    ('^', Some(char::from_u32((ch as u32) ^ 0x40).unwrap_or('?')), 1)
                } else {
                    let w = width(ch).min(2);
                    // 行頭に重ねる相手はいないので、1 桁として置く
                    (ch, None, if w == 0 && used == 0 { 1 } else { w })
                };
                let times = if ch == '\t' { job.tabstop - col % job.tabstop } else { 1 };
                for c in std::iter::repeat(a).take(times).chain(b) {
                    if used + w as usize > cols {
                        rows.push(std::mem::replace(&mut row, Row { lnum: None, cells: Vec::new() }));
                        used = 0;
                    }
                    row.cells.push(Cell { ch: c, w, rgb: run.rgb, flags: run.flags });
                    used += w as usize;
                    col += w as usize;
                }
            }
        }
        rows.push(row);
    }
    rows
}

/// 白い紙の上で読める色にする: 明るい色 (暗い配色の文字色) は、色味を残して暗くする
pub fn ink(rgb: u32) -> u32 {
    let (r, g, b) = ((rgb >> 16 & 0xff) as f32, (rgb >> 8 & 0xff) as f32, (rgb & 0xff) as f32);
    let y = 0.299 * r + 0.587 * g + 0.114 * b;
    const MAX_Y: f32 = 120.0;
    if y <= MAX_Y {
        return rgb;
    }
    let k = MAX_Y / y;
    ((r * k) as u32) << 16 | ((g * k) as u32) << 8 | (b * k) as u32
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn colorref(rgb: u32) -> COLORREF {
    COLORREF((rgb >> 16 & 0xff) | (rgb & 0xff00) | (rgb & 0xff) << 16)
}

/// 刷るときのフォント。本文のフォントにない字は、後ろの候補から探す
struct Fonts {
    hdc: HDC,
    /// フォント名の候補 (先頭が本文)
    faces: Vec<String>,
    height: i32,
    /// (候補の番号, 書体) → フォント
    made: HashMap<(usize, u8), HFONT>,
    /// 文字 → (候補の番号, 桁数)
    chars: HashMap<char, (usize, u8)>,
    cell_w: i32,
    selected: Option<(usize, u8)>,
}

impl Fonts {
    unsafe fn new(hdc: HDC, job: &Job) -> Fonts {
        let mut faces = vec![job.font.clone()];
        faces.extend(job.wide_font.clone());
        // 本文のフォントにない字 (日本語・記号・絵文字など) の受け皿
        for f in ["BIZ UDGothic", "MS Gothic", "Yu Gothic UI", "Malgun Gothic", "Microsoft YaHei", "Segoe UI Symbol", "Segoe UI Emoji"] {
            faces.push(f.to_string());
        }
        let height = -((job.pt * GetDeviceCaps(hdc, LOGPIXELSY) as f32 / 72.0).round() as i32).max(1);
        let mut f = Fonts { hdc, faces, height, made: HashMap::new(), chars: HashMap::new(), cell_w: 1, selected: None };
        f.select(0, 0);
        let mut sz = SIZE::default();
        let _ = GetTextExtentPoint32W(hdc, &[b'0' as u16], &mut sz);
        f.cell_w = sz.cx.max(1);
        f
    }

    unsafe fn select(&mut self, face: usize, flags: u8) {
        let key = (face, flags & (BOLD | ITALIC));
        if self.selected == Some(key) {
            return;
        }
        let (faces, height) = (&self.faces, self.height);
        let font = *self.made.entry(key).or_insert_with(|| {
            let mut lf = LOGFONTW { lfHeight: height, lfWeight: if key.1 & BOLD != 0 { 700 } else { 400 }, lfItalic: (key.1 & ITALIC != 0) as u8, ..Default::default() };
            lf.lfCharSet = DEFAULT_CHARSET;
            for (d, s) in lf.lfFaceName.iter_mut().take(31).zip(faces[face].encode_utf16()) {
                *d = s;
            }
            CreateFontIndirectW(&lf)
        });
        SelectObject(self.hdc, HGDIOBJ(font.0));
        self.selected = Some(key);
    }

    /// その字を出すフォント (候補の番号) と桁数。字の幅が 1.2 桁以上なら 2 桁にする
    unsafe fn lookup(&mut self, ch: char) -> (usize, u8) {
        if let Some(&v) = self.chars.get(&ch) {
            return v;
        }
        let mut buf = [0u16; 2];
        let units = ch.encode_utf16(&mut buf);
        let mut face = 0;
        // BMP の外は GetGlyphIndices で調べられないので、絵文字のフォント (最後の候補) に任せる
        if units.len() == 2 {
            face = self.faces.len() - 1;
        } else {
            for i in 0..self.faces.len() {
                self.select(i, 0);
                let mut gi = [0u16; 1];
                let n = GetGlyphIndicesW(self.hdc, PCWSTR(units.as_ptr()), 1, gi.as_mut_ptr(), 1 /* GGI_MARK_NONEXISTING_GLYPHS */);
                if n != GDI_ERROR as u32 && gi[0] != 0xffff {
                    face = i;
                    break;
                }
            }
        }
        self.select(face, 0);
        let mut sz = SIZE::default();
        let _ = GetTextExtentPoint32W(self.hdc, units, &mut sz);
        let w = if sz.cx <= 0 {
            0
        } else if sz.cx as f32 >= self.cell_w as f32 * 1.2 {
            2
        } else {
            1
        };
        self.chars.insert(ch, (face, w));
        (face, w)
    }

    unsafe fn free(&mut self) {
        SelectObject(self.hdc, GetStockObject(SYSTEM_FONT));
        for (_, f) in self.made.drain() {
            let _ = DeleteObject(HGDIOBJ(f.0));
        }
    }
}

/// 同じフォント・色が続く文字をまとめて、桁の位置に合わせて出す
unsafe fn draw_cells(f: &mut Fonts, x: i32, y: i32, cells: &[Cell]) {
    let mut i = 0;
    let mut pen = x;
    while i < cells.len() {
        let c = cells[i];
        let (face, _) = f.lookup(c.ch);
        let (mut text, mut dx) = (Vec::<u16>::new(), Vec::<i32>::new());
        let start = pen;
        while i < cells.len() {
            let d = cells[i];
            if d.rgb != c.rgb || d.flags != c.flags || f.lookup(d.ch).0 != face {
                break;
            }
            let mut buf = [0u16; 2];
            let units = d.ch.encode_utf16(&mut buf);
            let adv = d.w as i32 * f.cell_w;
            text.push(units[0]);
            dx.push(adv);
            if units.len() == 2 {
                text.push(units[1]);
                dx.push(0);
            }
            pen += adv;
            i += 1;
        }
        f.select(face, c.flags);
        SetTextColor(f.hdc, colorref(c.rgb.map(ink).unwrap_or(0)));
        let _ = ExtTextOutW(f.hdc, start, y, ETO_OPTIONS(0), None, PCWSTR(text.as_ptr()), text.len() as u32, Some(dx.as_ptr()));
    }
}

fn plain(s: &str, rgb: Option<u32>, w: &mut dyn FnMut(char) -> u8) -> Vec<Cell> {
    s.chars().filter(|c| !c.is_control()).map(|ch| Cell { ch, w: w(ch).clamp(1, 2), rgb, flags: 0 }).collect()
}

/// hdc に刷る。output があればプリンターではなくそのファイルに出す (テスト用)。刷ったページ数を返す
pub unsafe fn print_to(hdc: HDC, job: &Job, output: Option<&str>) -> Result<usize, String> {
    let cap = |i| GetDeviceCaps(hdc, i);
    let (dpi_x, dpi_y) = (cap(LOGPIXELSX) as f32, cap(LOGPIXELSY) as f32);
    // 座標は刷れる範囲の左上が原点。紙の端から MARGIN_MM の余白を取る (刷れない縁のほうが広ければそちら)
    let (mx, my) = ((MARGIN_MM / 25.4 * dpi_x) as i32, (MARGIN_MM / 25.4 * dpi_y) as i32);
    let left = (mx - cap(PHYSICALOFFSETX)).max(0);
    let top = (my - cap(PHYSICALOFFSETY)).max(0);
    let right = (cap(PHYSICALWIDTH) - mx - cap(PHYSICALOFFSETX)).min(cap(HORZRES));
    let bottom = (cap(PHYSICALHEIGHT) - my - cap(PHYSICALOFFSETY)).min(cap(VERTRES));

    let mut f = Fonts::new(hdc, job);
    let mut tm = TEXTMETRICW::default();
    let _ = GetTextMetricsW(hdc, &mut tm);
    let line_h = (tm.tmHeight + tm.tmExternalLeading).max(1);
    let cols_all = ((right - left) / f.cell_w).max(4) as usize;
    let gut = gutter(job).min(cols_all - 2);
    // ヘッダー 1 行と、その下の罫線のぶんの 1 行
    let body_top = top + line_h * 2;
    let per_page = ((bottom - body_top) / line_h).max(1) as usize;

    let rows = layout(job, cols_all - gut, &mut |ch| f.lookup(ch).1);
    let pages: Vec<&[Row]> = rows.chunks(per_page).collect();

    let title = wide(&job.title);
    let out = output.map(wide);
    let di = DOCINFOW {
        cbSize: std::mem::size_of::<DOCINFOW>() as i32,
        lpszDocName: PCWSTR(title.as_ptr()),
        lpszOutput: out.as_ref().map(|o| PCWSTR(o.as_ptr())).unwrap_or(PCWSTR::null()),
        ..Default::default()
    };
    if StartDocW(hdc, &di) <= 0 {
        f.free();
        // 「PDF として保存」の保存先を聞かれてキャンセルしたときもここに来る
        return Err("印刷を始められませんでした".into());
    }
    SetBkMode(hdc, TRANSPARENT);
    let grey = Some(0x80_8080);
    let pen = CreatePen(PS_SOLID, (dpi_y / 144.0).round().max(1.0) as i32, colorref(0x80_8080));
    let mut failed = false;
    for (n, page) in pages.iter().enumerate() {
        if StartPage(hdc) <= 0 {
            failed = true;
            break;
        }
        // StartPage で DC の中身が戻るプリンターがあるので、選び直す
        f.selected = None;
        SetBkMode(hdc, TRANSPARENT);
        // フォントが混ざっても字の下がそろうように、ベースラインで位置を決める
        SetTextAlign(hdc, TA_BASELINE | TA_LEFT);
        // ヘッダー: 左に名前、右にページ。名前が長ければ切る
        let pg = plain(&format!("{} / {}", n + 1, pages.len()), None, &mut |ch| f.lookup(ch).1);
        let pg_w: usize = pg.iter().map(|c| c.w as usize).sum();
        let mut name = plain(&job.title, None, &mut |ch| f.lookup(ch).1);
        let mut used = 0;
        let room = cols_all.saturating_sub(pg_w + 2);
        name.retain(|c| {
            used += c.w as usize;
            used <= room
        });
        draw_cells(&mut f, left, top + tm.tmAscent, &name);
        let cw = f.cell_w;
        draw_cells(&mut f, left + (cols_all - pg_w.min(cols_all)) as i32 * cw, top + tm.tmAscent, &pg);
        let old = SelectObject(hdc, HGDIOBJ(pen.0));
        let ly = top + line_h + line_h / 2;
        let _ = MoveToEx(hdc, left, ly, None);
        let _ = LineTo(hdc, left + cols_all as i32 * cw, ly);
        SelectObject(hdc, old);
        for (r, row) in page.iter().enumerate() {
            let y = body_top + r as i32 * line_h + tm.tmAscent;
            if let (true, Some(l)) = (gut > 0, row.lnum) {
                let num = plain(&format!("{:>1$}", l, gut - 1), grey, &mut |_| 1);
                draw_cells(&mut f, left, y, &num);
            }
            draw_cells(&mut f, left + gut as i32 * cw, y, &row.cells);
        }
        if EndPage(hdc) <= 0 {
            failed = true;
            break;
        }
    }
    f.free();
    let _ = DeleteObject(HGDIOBJ(pen.0));
    if failed {
        AbortDoc(hdc);
        return Err("印刷の途中で失敗しました".into());
    }
    if EndDoc(hdc) <= 0 {
        return Err("印刷を終えられませんでした".into());
    }
    Ok(pages.len())
}

thread_local! {
    /// 前回の印刷ダイアログの設定 (プリンター・用紙の向きなど)。次に出すときの初期値にする
    static LAST: std::cell::Cell<(HGLOBAL, HGLOBAL)> = const { std::cell::Cell::new((HGLOBAL(std::ptr::null_mut()), HGLOBAL(std::ptr::null_mut()))) };
}

/// 印刷ダイアログを出して刷る。キャンセルなら Ok(None)、刷ったら Ok(ページ数)
pub unsafe fn run(owner: HWND, job: &Job) -> Result<Option<usize>, String> {
    let (dm, dn) = LAST.get();
    let mut pd = PRINTDLGW {
        lStructSize: std::mem::size_of::<PRINTDLGW>() as u32,
        hwndOwner: owner,
        hDevMode: dm,
        hDevNames: dn,
        // 刷る範囲は :WingnvimPrint の行の範囲で決めるので、ページと選択範囲の欄は出さない
        Flags: PD_RETURNDC | PD_NOPAGENUMS | PD_NOSELECTION | PD_USEDEVMODECOPIESANDCOLLATE,
        ..Default::default()
    };
    let ok = PrintDlgW(&mut pd).as_bool();
    // ダイアログが作り直したハンドルを覚えておく (キャンセルでも、選び直したプリンターは残る)
    LAST.set((pd.hDevMode, pd.hDevNames));
    if !ok {
        let e = CommDlgExtendedError();
        return if e.0 == 0 { Ok(None) } else { Err(format!("印刷ダイアログを出せませんでした ({:#x})", e.0)) };
    }
    if pd.hDC.is_invalid() {
        return Err("プリンターを使えませんでした".into());
    }
    let r = print_to(pd.hDC, job, None);
    let _ = DeleteDC(pd.hDC);
    r.map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(lines: &[&str], number: bool) -> Job {
        Job {
            title: "t".into(),
            font: "Consolas".into(),
            wide_font: None,
            pt: DEFAULT_PT,
            number,
            first_line: 1,
            tabstop: 4,
            lines: lines.iter().map(|l| vec![Run { text: l.to_string(), rgb: None, flags: 0 }]).collect(),
        }
    }

    fn w(ch: char) -> u8 {
        if ch as u32 >= 0x3000 {
            2
        } else if ch == '\u{301}' {
            0
        } else {
            1
        }
    }

    fn text(r: &Row) -> String {
        r.cells.iter().map(|c| c.ch).collect()
    }

    #[test]
    fn layout_wraps_long_lines_and_numbers_only_the_first_row() {
        let rows = layout(&job(&["abcdefgh", "", "xy"], true), 3, &mut w);
        let got: Vec<(Option<usize>, String)> = rows.iter().map(|r| (r.lnum, text(r))).collect();
        assert_eq!(
            got,
            vec![(Some(1), "abc".into()), (None, "def".into()), (None, "gh".into()), (Some(2), "".into()), (Some(3), "xy".into())]
        );
    }

    #[test]
    fn layout_does_not_split_a_wide_char_across_rows() {
        let rows = layout(&job(&["aあいう"], false), 4, &mut w);
        assert_eq!(rows.iter().map(text).collect::<Vec<_>>(), vec!["aあ", "いう"]);
        // 1 行に入らない幅でも止まらない
        assert_eq!(layout(&job(&["あい"], false), 1, &mut w).len(), 2);
    }

    #[test]
    fn layout_expands_tabs_and_shows_control_chars() {
        let rows = layout(&job(&["a\tb\t\u{1}"], false), 80, &mut w);
        assert_eq!(text(&rows[0]), "a   b   ^A");
        // 折り返した先でも、タブの位置は行の先頭から数える
        let rows = layout(&job(&["abcde\tx"], false), 6, &mut w);
        assert_eq!(rows.iter().map(text).collect::<Vec<_>>(), vec!["abcde ", "  x"]);
    }

    #[test]
    fn layout_keeps_combining_marks_with_their_base() {
        let rows = layout(&job(&["ae\u{301}b"], false), 2, &mut w);
        assert_eq!(rows.iter().map(text).collect::<Vec<_>>(), vec!["ae\u{301}", "b"]);
    }

    #[test]
    fn gutter_fits_the_last_line_number() {
        assert_eq!(gutter(&job(&["a"], false)), 0);
        assert_eq!(gutter(&job(&["a"], true)), 4);
        let mut j = job(&["a", "b"], true);
        j.first_line = 9999;
        assert_eq!(gutter(&j), 6);
    }

    #[test]
    fn ink_darkens_light_colours_only() {
        assert_eq!(ink(0x000000), 0x000000);
        assert_eq!(ink(0x800000), 0x800000);
        let y = |c: u32| 0.299 * (c >> 16 & 0xff) as f32 + 0.587 * (c >> 8 & 0xff) as f32 + 0.114 * (c & 0xff) as f32;
        for c in [0xffffffu32, 0xffff00, 0x80ff80, 0xe0e0e0] {
            assert!(y(ink(c)) <= 121.0, "{c:06x} -> {:06x}", ink(c));
        }
        // 色味は残る
        let c = ink(0xffff00);
        assert!(c >> 16 & 0xff > 0 && c & 0xff == 0);
    }

    #[test]
    fn job_from_args_reads_runs() {
        let line = Value::Array(vec![Value::from("ab"), Value::from(-1), Value::from(0), Value::from("c"), Value::from(0xff0000), Value::from(3)]);
        let args = [Value::from("name"), Value::from(true), Value::from(5), Value::from(2), Value::Array(vec![line])];
        let j = Job::from_args(&args, "F".into(), None, 9.0);
        assert_eq!((j.title.as_str(), j.number, j.first_line, j.tabstop), ("name", true, 5, 2));
        assert_eq!(
            j.lines,
            vec![vec![Run { text: "ab".into(), rgb: None, flags: 0 }, Run { text: "c".into(), rgb: Some(0xff0000), flags: 3 }]]
        );
    }

    /// 「Microsoft Print to PDF」で実際に刷ってみる (このプリンターがなければ飛ばす)
    #[test]
    fn prints_pages_to_a_pdf() {
        unsafe {
            let hdc = CreateDCW(PCWSTR::null(), PCWSTR(wide("Microsoft Print to PDF").as_ptr()), PCWSTR::null(), None);
            if hdc.is_invalid() {
                eprintln!("Microsoft Print to PDF がないので飛ばす");
                return;
            }
            let mut j = job(&[], true);
            j.title = "印刷のテスト.rs".into();
            for i in 0..150 {
                j.lines.push(vec![
                    Run { text: "let".into(), rgb: Some(0xff80ff), flags: BOLD },
                    Run { text: format!(" x{i} = \"日本語と ○ と emoji 😀\";\t"), rgb: None, flags: 0 },
                    Run { text: "// コメント ".repeat(if i % 10 == 0 { 12 } else { 1 }), rgb: Some(0x80c080), flags: ITALIC },
                ]);
            }
            let out = std::env::var("WINGNVIM_PRINT_TEST_OUT")
                .unwrap_or_else(|_| std::env::temp_dir().join(format!("wingnvim-print-test-{}.pdf", std::process::id())).to_string_lossy().into_owned());
            let pages = print_to(hdc, &j, Some(&out));
            let _ = DeleteDC(hdc);
            let pages = pages.expect("刷れる");
            assert!(pages >= 3, "150 行あまりは 3 ページ以上になる: {pages}");
            let head = std::fs::read(&out).expect("PDF ができる");
            assert!(head.starts_with(b"%PDF"), "PDF になっている");
            if std::env::var("WINGNVIM_PRINT_TEST_OUT").is_err() {
                let _ = std::fs::remove_file(&out);
            }
        }
    }
}
