//! Direct2D / DirectWrite によるグリッド描画。

use crate::grid::{Grid, Rgb, Underline};
use crate::Bar;
use windows::core::{w, Interface, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;

pub const SCROLLBAR_W: f32 = 10.0;

/// タブバーの描画情報 (レイアウトは App 側で計算する)
pub struct TabDraw {
    pub x0: f32,
    pub x1: f32,
    /// 段の上端・下端 (y)
    pub y0: f32,
    pub y1: f32,
    pub name: String,
    /// タブ番号 (1 始まり)。左上に上付きで描く
    pub number: usize,
    /// タブ名の元の文字列 (フルパス)。ポップアップに出す
    pub full: String,
    /// ポップアップを出すか
    pub tip: bool,
    pub active: bool,
    pub hover: bool,
    pub close_hover: bool,
}

pub struct TabBar {
    /// バー全体の高さ (段数 × row_h)
    pub h: f32,
    /// 1 段の高さ
    pub row_h: f32,
    pub tabs: Vec<TabDraw>,
    /// 新規タブ「+」ボタンの矩形 (x0, x1) とその段の上端 y
    pub plus: (f32, f32),
    pub plus_y: f32,
    pub plus_hover: bool,
    /// タブをドラッグ中の挿入位置の目印 (x, y0, y1)
    pub drop_mark: Option<(f32, f32, f32)>,
}

/// 桁 (x から avail px) に収まらない字形の、描く位置と横の倍率。
/// 字形の送り幅には左右の余白が含まれるので、実際に線のある範囲 (インク) を桁の中央に合わせる。
/// インクが桁に収まるなら縮めず、収まらないぶんだけ縮める (送り幅で縮めるより長体が弱くて済む)
unsafe fn fit_glyph(layout: &IDWriteTextLayout, maxw: f32, x: f32, avail: f32, gw: f32) -> (f32, f32) {
    let (ink_l, ink_w) = match layout.GetOverhangMetrics() {
        Ok(o) => {
            let l = -o.left;
            let r = maxw + o.right;
            if r - l > 1.0 && l > -gw && r < gw * 2.0 { (l, r - l) } else { (0.0, gw) }
        }
        Err(_) => (0.0, gw),
    };
    let s = (avail / ink_w).min(1.0);
    (x + (avail - ink_w * s) / 2.0 - ink_l * s, s)
}

/// 罫線・ブロック要素 (U+2500〜259F) と Powerline の記号。隣の桁の字形とつながるように作られているので、
/// はみ出させたりインクを中央に寄せたりせず、字形の枠を桁の枠にそのまま合わせる
fn joins_cells(text: &str) -> bool {
    matches!(text.chars().next().map(|c| c as u32), Some(0x2500..=0x259F | 0xE0B0..=0xE0BF))
}

/// 文字の下に引く線の寸法 (px)。行の高さ・文字の大きさから決め、どの種類も行の枠の中に収める
struct LineMetrics {
    /// 行の高さ
    ch: f32,
    /// 線の太さ
    t: f32,
    /// 波線の高さ (線の太さを含む)
    curl_h: f32,
}

impl LineMetrics {
    /// px: 文字の大きさ、ch: 行の高さ、baseline: 行の上端からベースラインまで
    fn new(px: f32, ch: f32, baseline: f32) -> Self {
        let t = (px * 0.05).round().max(1.0);
        // 波は文字に重ならないようベースラインより下に収める。ただし波と分かる高さは残す
        let least = t + 2.0;
        let curl_h = (px * 0.2).round().min((ch - baseline).floor()).max(least);
        LineMetrics { ch, t, curl_h }
    }

    /// x0〜x1 に引く線の四角 (左, 上, 右, 下)。上下は行の上端から。波線は含まない。
    /// 点と破線の位置は x0 からでなく画面の左端から数えるので、属性の違うセルが並んでも間隔が揃う
    fn rects(&self, kind: Underline, x0: f32, x1: f32) -> Vec<(f32, f32, f32, f32)> {
        let (ch, t) = (self.ch, self.t);
        let one = ch - t - 1.0;
        let broken = |on: f32, off: f32| {
            let step = on + off;
            ((x0 / step).floor() as i64..(x1 / step).ceil() as i64)
                .map(|k| k as f32 * step)
                .map(|x| (x.max(x0), one, (x + on).min(x1), one + t))
                .filter(|r| r.2 > r.0)
                .collect()
        };
        match kind {
            Underline::Curl => Vec::new(),
            Underline::Line => vec![(x0, one, x1, one + t)],
            Underline::Double => vec![(x0, ch - t * 3.0, x1, ch - t * 2.0), (x0, ch - t, x1, ch)],
            Underline::Dotted => broken(t, t),
            Underline::Dashed => broken(t * 4.0, t * 2.0),
        }
    }

    /// 波線の中心が通る高さ (上端, 下端)。行の上端から
    fn curl(&self) -> (f32, f32) {
        (self.ch - self.curl_h + self.t / 2.0, self.ch - self.t / 2.0)
    }
}

/// 文字を描くときのオプション。カラーフォント (絵文字) は色付きで描く。指定しないと単色の輪郭になる
const TEXT_COLOR: D2D1_DRAW_TEXT_OPTIONS = D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT;
const TEXT_CLIP: D2D1_DRAW_TEXT_OPTIONS = D2D1_DRAW_TEXT_OPTIONS(D2D1_DRAW_TEXT_OPTIONS_CLIP.0 | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT.0);

#[derive(Clone)]
pub struct FontSpec {
    pub name: String,
    pub pt: f32,
}

impl FontSpec {
    /// "A:h12,B:h12" のカンマ区切りを候補の列として解釈する (空なら default 1 つ)。
    pub fn parse_list(s: &str, default: &FontSpec) -> Vec<FontSpec> {
        let v: Vec<FontSpec> = s.split(',').filter(|e| !e.trim().is_empty()).map(|e| Self::parse(e, default)).collect();
        if v.is_empty() { vec![Self::parse("", default)] } else { v }
    }

    /// "Myrica M:h12" 形式 (カンマ区切りは先頭のみ) を解釈する。
    pub fn parse(s: &str, default: &FontSpec) -> FontSpec {
        let first = s.split(',').next().unwrap_or("").trim();
        if first.is_empty() {
            return FontSpec { name: default.name.clone(), pt: default.pt };
        }
        let mut parts = first.split(':');
        let name = parts.next().unwrap_or("").replace('_', " ");
        let mut pt = default.pt;
        for p in parts {
            if let Some(h) = p.strip_prefix('h') {
                if let Ok(v) = h.parse::<f32>() {
                    pt = v;
                }
            }
        }
        FontSpec { name: if name.is_empty() { default.name.clone() } else { name }, pt }
    }
}

pub struct Renderer {
    d2d: ID2D1Factory,
    dw: IDWriteFactory,
    rt: Option<ID2D1HwndRenderTarget>,
    brush: Option<ID2D1SolidColorBrush>,
    formats: [IDWriteTextFormat; 4], // normal, bold, italic, bold+italic
    /// タブ番号用の小さいフォント (本文の 0.65 倍)
    small: IDWriteTextFormat,
    /// フォントの合字 (=> など) を描くか
    pub ligatures: bool,
    pub cell_w: f32,
    pub cell_h: f32,
    pub baseline: f32,
    pub font: FontSpec,
    pub dpi: f32,
    /// 行の間に足す px (linespace)
    pub linespace: f32,
    /// 全角文字のフォント (guifontwide)。NUL 終端
    wide: Option<Vec<u16>>,
    /// 本文のフォントでは全角幅だが、別のフォントなら 1 桁に収まる文字 (Ā など) → narrow_fonts の番号。
    /// メモ帳 (Consolas) で半角に見える文字は半角のまま出す
    narrow: std::collections::HashMap<u32, u8>,
    /// narrow で使うフォント名。NUL 終端
    narrow_fonts: Vec<Vec<u16>>,
    pub wide_name: Option<String>,
    /// 入っているフォントから文字を探す対応表。作れなければ Windows の選び方のまま
    fallback: Option<IDWriteFontFallback>,
    /// 対応表を別スレッドで作っているあいだの受け口。作るのに数十 ms かかるので、起動を待たせない
    fallback_job: Option<std::sync::mpsc::Receiver<usize>>,
}

/// もともと見えない文字 (幅のない空白、書字方向の指定、字形の選択など)。描かれなくて正しい
fn meant_invisible(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        || matches!(c as u32,
            0xAD | 0x34F | 0x61C | 0x115F..=0x1160 | 0x17B4..=0x17B5 | 0x180B..=0x180F | 0x200B..=0x200F | 0x202A..=0x202E
            | 0x2060..=0x206F | 0x3164 | 0xFE00..=0xFE0F | 0xFEFF | 0xFFA0 | 0xFFF0..=0xFFF8
            | 0x1BCA0..=0x1BCA3 | 0x1D173..=0x1D17A | 0xE0000..=0xE0FFF)
}

/// 代替フォントを当てない範囲。英数字と、フォントごとに意味の違う私用領域 (アイコンなど)
const NO_FALLBACK: [(u32, u32); 3] = [(0, 0x7F), (0xE000, 0xF8FF), (0xF0000, 0x10FFFF)];

/// ranges のうち、have (重なりのない昇順) に入っていない部分
fn uncovered(ranges: &[(u32, u32)], have: &[(u32, u32)]) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    for &(mut a, b) in ranges {
        for &(x, y) in have {
            if y < a {
                continue;
            }
            if x > b {
                break;
            }
            if x > a {
                out.push((a, x - 1));
            }
            a = y.saturating_add(1);
            if y >= b {
                break;
            }
        }
        if a <= b && have.iter().all(|&(x, y)| a > y || b < x) {
            out.push((a, b));
        }
    }
    out
}

/// have に new を足して、重なりのない昇順に直す
fn cover(have: &mut Vec<(u32, u32)>, new: &[(u32, u32)]) {
    have.extend_from_slice(new);
    have.sort();
    let mut out: Vec<(u32, u32)> = Vec::with_capacity(have.len());
    for &(a, b) in have.iter() {
        match out.last_mut() {
            Some(last) if a <= last.1.saturating_add(1) => last.1 = last.1.max(b),
            _ => out.push((a, b)),
        }
    }
    *have = out;
}

/// 旗になる文字。2 つ並べて国旗にする文字と、黒い旗に地域の記号を続けて地域の旗にする文字
const FLAGS: [(u32, u32); 3] = [(0x1F1E6, 0x1F1FF), (0x1F3F4, 0x1F3F4), (0xE0020, 0xE007F)];

/// Windows の代替フォント選びが拾わない文字を、入っているフォントから探して描くための対応表。
/// Windows の選び方を先に試すので、これまで描けていた文字のフォントは変わらない。
/// 国旗だけは別で、Windows の絵文字フォントには旗の絵がなく英字になるので、
/// ほかの色つきの絵文字フォントが入っていれば、そちらを先に使う
unsafe fn make_fallback(dw: &IDWriteFactory) -> windows::core::Result<IDWriteFontFallback> {
    let dw2: IDWriteFactory2 = dw.cast()?;
    let builder = dw2.CreateFontFallbackBuilder()?;
    let system = dw2.GetSystemFontFallback()?;
    let mut all: Option<IDWriteFontCollection> = None;
    dw.GetSystemFontCollection(&mut all, false)?;
    let Some(all) = all else {
        builder.AddMappings(&system)?;
        return builder.CreateFontFallback();
    };
    // 同じ文字を持つフォントが複数あるときは、絵文字と記号のために Windows が用意しているものを先に使う
    let mut order: Vec<u32> = Vec::new();
    for name in ["Segoe UI Emoji", "Segoe UI Symbol", "Segoe UI Historic"] {
        let (mut i, mut found) = (0u32, windows::Win32::Foundation::BOOL(0));
        if all.FindFamilyName(PCWSTR(to_wide(name).as_ptr()), &mut i, &mut found).is_ok() && found.as_bool() {
            order.push(i);
        }
    }
    let windows_own = order.len();
    let rest: Vec<u32> = (0..all.GetFontFamilyCount()).filter(|i| !order.contains(i)).collect();
    order.extend(rest);
    // (名前, 持っている文字の範囲, 色つきか)
    let fonts: Vec<(Vec<u16>, Vec<(u32, u32)>, bool)> = order
        .iter()
        .map(|&i| -> windows::core::Result<_> {
            let family = all.GetFontFamily(i)?;
            let font: IDWriteFont1 = family.GetFirstMatchingFont(DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL)?.cast()?;
            let mut n = 0u32;
            let _ = font.GetUnicodeRanges(None, &mut n);
            let mut ranges = vec![DWRITE_UNICODE_RANGE::default(); n as usize];
            font.GetUnicodeRanges(Some(&mut ranges), &mut n)?;
            let names = family.GetFamilyNames()?;
            let mut name = vec![0u16; names.GetStringLength(0)? as usize + 1];
            names.GetString(0, &mut name)?;
            let mut ranges: Vec<(u32, u32)> = ranges.iter().map(|r| (r.first, r.last)).collect();
            ranges.sort();
            let color = font.cast::<IDWriteFont2>().is_ok_and(|f| f.IsColorFont().as_bool());
            Ok((name, ranges, color))
        })
        .map(|f| f.unwrap_or_default())
        .collect();
    let map = |ranges: &[(u32, u32)], name: &[u16]| {
        let ranges: Vec<DWRITE_UNICODE_RANGE> = ranges.iter().map(|&(first, last)| DWRITE_UNICODE_RANGE { first, last }).collect();
        builder.AddMapping(&ranges, &[name.as_ptr()], &all, PCWSTR::null(), PCWSTR::null(), 1.0)
    };
    for (name, ranges, color) in fonts.iter().skip(windows_own) {
        if *color && uncovered(&FLAGS[..1], ranges).is_empty() {
            let _ = map(&FLAGS, name);
        }
    }
    builder.AddMappings(&system)?;
    let mut have: Vec<(u32, u32)> = NO_FALLBACK.to_vec();
    for (name, ranges, _) in &fonts {
        let new = uncovered(ranges, &have);
        if !new.is_empty() && map(&new, name).is_ok() {
            cover(&mut have, &new);
        }
    }
    builder.CreateFontFallback()
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn color(c: Rgb) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((c.0 >> 16) & 0xff) as f32 / 255.0,
        g: ((c.0 >> 8) & 0xff) as f32 / 255.0,
        b: (c.0 & 0xff) as f32 / 255.0,
        a: 1.0,
    }
}

impl Renderer {
    /// 既定フォントがなければこの順に代替する
    pub const FALLBACK_FONTS: [&'static str; 3] = ["Consolas", "Courier New", "MS Gothic"];

    pub fn new(font: FontSpec, dpi: f32) -> windows::core::Result<Self> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let mut font = font;
            if !Self::family_exists(&dw, &font.name) {
                if let Some(alt) = Self::FALLBACK_FONTS.iter().find(|n| Self::family_exists(&dw, n)) {
                    font.name = alt.to_string();
                }
            }
            let (formats, cell_w, cell_h, baseline) = Self::make_formats(&dw, &font, dpi, 0.0, None)?;
            let small = Self::make_small(&dw, &font, dpi)?;
            Ok(Renderer { ligatures: true, fallback: None, fallback_job: None, d2d, dw, rt: None, brush: None, formats, small, cell_w, cell_h, baseline, font, dpi, linespace: 0.0, wide: None, narrow: Default::default(), narrow_fonts: Vec::new(), wide_name: None })
        }
    }

    /// システムのフォントコレクションにそのファミリー名があるか
    unsafe fn family_exists(dw: &IDWriteFactory, name: &str) -> bool {
        let mut coll: Option<IDWriteFontCollection> = None;
        if dw.GetSystemFontCollection(&mut coll, false).is_err() {
            return true; // 判定できなければ DirectWrite の代替に任せる
        }
        let Some(coll) = coll else { return true };
        let wide = to_wide(name);
        let mut idx = 0u32;
        let mut exists = windows::Win32::Foundation::BOOL(0);
        coll.FindFamilyName(PCWSTR(wide.as_ptr()), &mut idx, &mut exists).is_ok() && exists.as_bool()
    }

    /// 代替フォントの対応表を、その場で作って使う (字形の幅を測るとき用。別スレッドで呼ぶこと)
    pub fn load_fallback(&mut self) {
        if self.fallback.is_none() {
            self.fallback = unsafe { make_fallback(&self.dw) }.ok();
            let _ = self.set_font(self.font.clone(), self.dpi);
        }
    }

    /// 代替フォントの対応表を別スレッドで作り始め、できていたら使い始める。できたら窓を描き直させる
    fn poll_fallback(&mut self, hwnd: HWND) {
        if self.fallback.is_some() {
            return;
        }
        let Some(rx) = &self.fallback_job else {
            let (tx, rx) = std::sync::mpsc::channel();
            let h = hwnd.0 as isize;
            std::thread::spawn(move || unsafe {
                let made = DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED).and_then(|dw| make_fallback(&dw));
                if let Ok(f) = made {
                    if tx.send(f.into_raw() as usize).is_ok() {
                        let _ = windows::Win32::Graphics::Gdi::InvalidateRect(HWND(h as *mut _), None, false);
                    }
                }
            });
            self.fallback_job = Some(rx);
            return;
        };
        if let Ok(p) = rx.try_recv() {
            self.fallback = Some(unsafe { IDWriteFontFallback::from_raw(p as *mut _) });
            let _ = self.set_font(self.font.clone(), self.dpi);
        }
    }

    /// どのフォントにもない文字のうち、DirectWrite が代わりの記号 (□) も出さず、幅 0 で何も描かないもの
    /// (新しい規格で足された文字など) に、ほかの文字と同じ □ を出す。そういう文字でなければ None。
    /// l は text を幅 max で並べたレイアウト、gw はその幅
    unsafe fn tofu_for(&self, text: &str, l: &IDWriteTextLayout, gw: f32, max: f32, fi: usize) -> Option<(IDWriteTextLayout, f32)> {
        let first = text.chars().next()?;
        if gw >= 0.5 || meant_invisible(first) {
            return None;
        }
        let o = l.GetOverhangMetrics().ok()?;
        if max + o.right > -o.left + 0.01 {
            return None; // 何か描かれる (単独の結合文字など)
        }
        // 割り当てのない番号を描かせると、本文のフォントの □ になる
        let tofu = self.dw.CreateTextLayout(&[0x378], &self.formats[fi], max, self.cell_h).ok()?;
        let mut m = DWRITE_TEXT_METRICS::default();
        tofu.GetMetrics(&mut m).ok()?;
        Some((tofu, m.widthIncludingTrailingWhitespace))
    }

    pub fn font_exists(&self, name: &str) -> bool {
        unsafe { Self::family_exists(&self.dw, name) }
    }

    unsafe fn make_small(dw: &IDWriteFactory, font: &FontSpec, dpi: f32) -> windows::core::Result<IDWriteTextFormat> {
        let px = font.pt * dpi / 72.0 * 0.65;
        let name = to_wide(&font.name);
        let f = dw.CreateTextFormat(
            PCWSTR(name.as_ptr()),
            None,
            DWRITE_FONT_WEIGHT_BOLD,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            px,
            w!("ja-jp"),
        )?;
        f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        Ok(f)
    }

    unsafe fn make_formats(
        dw: &IDWriteFactory,
        font: &FontSpec,
        dpi: f32,
        linespace: f32,
        fallback: Option<&IDWriteFontFallback>,
    ) -> windows::core::Result<([IDWriteTextFormat; 4], f32, f32, f32)> {
        let px = font.pt * dpi / 72.0;
        let name = to_wide(&font.name);
        let mk = |weight, style| -> windows::core::Result<IDWriteTextFormat> {
            let f = dw.CreateTextFormat(
                PCWSTR(name.as_ptr()),
                None,
                weight,
                style,
                DWRITE_FONT_STRETCH_NORMAL,
                px,
                w!("ja-jp"),
            )?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            if let (Some(fb), Ok(f1)) = (fallback, f.cast::<IDWriteTextFormat1>()) {
                let _ = f1.SetFontFallback(fb);
            }
            Ok(f)
        };
        let normal = mk(DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL)?;
        // セル寸法を "W" のレイアウトから求める
        let probe = dw.CreateTextLayout(&to_wide("W")[..1], &normal, 1000.0, 1000.0)?;
        let mut m = DWRITE_TEXT_METRICS::default();
        probe.GetMetrics(&mut m)?;
        let mut lm = [DWRITE_LINE_METRICS::default(); 1];
        let mut n = 0u32;
        let _ = probe.GetLineMetrics(Some(&mut lm), &mut n);
        let cell_w = m.widthIncludingTrailingWhitespace.ceil();
        // ベースラインを切り上げると下側 (ディセンダ) の余地が 1px 足りなくなり g や j の下が
        // 切れることがあるので、上下それぞれを切り上げてから足す
        // linespace は gvim と同じく半分を上に、残りを下に足す
        let ls = linespace.max(0.0).round();
        let baseline = lm[0].baseline.ceil() + (ls / 2.0).floor();
        let descent = (m.height - lm[0].baseline).ceil();
        let cell_h = baseline + descent + (ls - (ls / 2.0).floor());
        let formats = [
            normal,
            mk(DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_STYLE_NORMAL)?,
            mk(DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_ITALIC)?,
            mk(DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_STYLE_ITALIC)?,
        ];
        for f in &formats {
            f.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, cell_h, baseline)?;
        }
        Ok((formats, cell_w, cell_h, baseline))
    }

    /// 文字列の表示幅 (px)
    #[allow(dead_code)]
    pub fn measure(&self, text: &str) -> f32 {
        unsafe {
            let wide: Vec<u16> = text.encode_utf16().collect();
            if let Ok(layout) = self.dw.CreateTextLayout(&wide, &self.formats[0], 100000.0, self.cell_h) {
                let mut m = DWRITE_TEXT_METRICS::default();
                if layout.GetMetrics(&mut m).is_ok() {
                    return m.widthIncludingTrailingWhitespace;
                }
            }
            0.0
        }
    }

    /// 別のフォントなら 1 桁に収まる文字の対応表 (scan_glyphs の結果) を入れる。fonts はそのフォントの候補
    pub fn set_narrow(&mut self, fonts: &[String], map: Vec<(u32, u8)>) {
        self.narrow_fonts = fonts.iter().map(|f| to_wide(f)).collect();
        self.narrow = map.into_iter().collect();
    }

    /// 字形が 1 桁からはみ出す文字を調べる。alts (別のフォントの候補) のどれかなら 1 桁に収まる文字は
    /// (文字, alts の番号) で返し、どれでも収まらない文字は範囲で返す。
    /// はみ出すとみなすのは、字形の送り幅が 1.2 桁以上の文字 (CJK など、もともと 2 桁の範囲は調べない)。
    /// 1 万 8 千字ほどレイアウトを作るので時間がかかる。別スレッドで呼ぶこと
    pub fn scan_glyphs(&self, alts: &[String]) -> (Vec<(u32, u32)>, Vec<(u32, u8)>) {
        const SCAN: [(u32, u32); 9] = [
            (0xA0, 0x10FF),
            (0x1160, 0x2E7F),
            (0xA4D0, 0xABFF),
            (0xD7B0, 0xD7FF),
            (0xFB00, 0xFE2F),
            (0xFE50, 0xFEFF),
            (0xFF61, 0xFFDF),
            (0x1D400, 0x1D7FF),
            (0x1F000, 0x1FAFF),
        ];
        let alts: Vec<Vec<u16>> = alts.iter().map(|a| to_wide(a)).collect();
        let mut narrow: Vec<(u32, u8)> = Vec::new();
        let mut out: Vec<(u32, u32)> = Vec::new();
        for (a, b) in SCAN {
            for cp in a..=b {
                // 点字はプラグインがグラフに使う。1 桁に縮めても読めるので 1 桁のままにする
                if (0x2800..=0x28FF).contains(&cp) {
                    continue;
                }
                let Some(ch) = char::from_u32(cp) else { continue };
                let mut buf = [0u16; 2];
                let w = ch.encode_utf16(&mut buf);
                let wide = unsafe {
                    let Ok(l) = self.dw.CreateTextLayout(w, &self.formats[0], 1000.0, 1000.0) else { continue };
                    let mut m = DWRITE_TEXT_METRICS::default();
                    l.GetMetrics(&mut m).is_ok() && m.widthIncludingTrailingWhitespace >= self.cell_w * 1.2
                };
                let alt = wide.then(|| {
                    alts.iter().position(|name| unsafe {
                        let Ok(l) = self.dw.CreateTextLayout(w, &self.formats[0], 1000.0, 1000.0) else { return false };
                        let _ = l.SetFontFamilyName(PCWSTR(name.as_ptr()), DWRITE_TEXT_RANGE { startPosition: 0, length: w.len() as u32 });
                        let mut m = DWRITE_TEXT_METRICS::default();
                        l.GetMetrics(&mut m).is_ok() && m.widthIncludingTrailingWhitespace <= self.cell_w * 1.15
                    })
                }).flatten();
                if let Some(k) = alt {
                    narrow.push((cp, k as u8));
                } else if wide {
                    match out.last_mut() {
                        Some(last) if last.1 + 1 == cp => last.1 = cp,
                        _ => out.push((cp, cp)),
                    }
                }
            }
        }
        (out, narrow)
    }

    pub fn set_font(&mut self, font: FontSpec, dpi: f32) -> windows::core::Result<()> {
        unsafe {
            let (formats, w, h, b) = Self::make_formats(&self.dw, &font, dpi, self.linespace, self.fallback.as_ref())?;
            self.small = Self::make_small(&self.dw, &font, dpi)?;
            self.formats = formats;
            self.cell_w = w;
            self.cell_h = h;
            self.baseline = b;
            self.font = font;
            self.dpi = dpi;
        }
        Ok(())
    }

    /// 行間を変える (セルの高さが変わる)
    pub fn set_linespace(&mut self, ls: f32) -> windows::core::Result<()> {
        if ls == self.linespace {
            return Ok(());
        }
        self.linespace = ls;
        self.set_font(self.font.clone(), self.dpi)
    }

    /// 全角文字のフォント (None なら本文のフォントのまま)
    pub fn set_wide_font(&mut self, name: Option<String>) {
        self.wide = name.as_ref().map(|n| to_wide(n));
        self.wide_name = name;
    }

    /// guifontwide: row[start..end] を並べたレイアウトのうち、全角 (2 セル) の文字だけ wide のフォントにする
    unsafe fn apply_wide(&self, layout: &IDWriteTextLayout, row: &[crate::grid::Cell], start: usize, end: usize) {
        let mut off = 0u32;
        for i in start..end {
            let t = &row[i].text;
            let n = t.encode_utf16().count() as u32;
            if n > 1 && t.contains(|c| matches!(c, '\u{FE0F}' | '\u{20E3}' | '\u{1F3FB}'..='\u{1F3FF}')) {
                // 絵文字として描く指定のある組み合わせ (1️⃣ など) と、肌の色を付けた組み合わせ (☝🏽 など)。
                // 先頭がふつうの文字だと本文のフォントで描かれて、枠だけになったり、手と色の四角に
                // 分かれたりするので、絵文字フォントを指定する
                let _ = layout.SetFontFamilyName(windows::core::w!("Segoe UI Emoji"), DWRITE_TEXT_RANGE { startPosition: off, length: n });
            } else if let Some(k) = (!(i + 1 < row.len() && row[i + 1].text.is_empty()))
                .then(|| t.chars().next().and_then(|c| self.narrow.get(&(c as u32))))
                .flatten()
            {
                if let Some(name) = self.narrow_fonts.get(*k as usize) {
                    let _ = layout.SetFontFamilyName(PCWSTR(name.as_ptr()), DWRITE_TEXT_RANGE { startPosition: off, length: n });
                }
            } else if let Some(name) = &self.wide {
                if n > 0 && i + 1 < row.len() && row[i + 1].text.is_empty() {
                    let _ = layout.SetFontFamilyName(PCWSTR(name.as_ptr()), DWRITE_TEXT_RANGE { startPosition: off, length: n });
                }
            }
            off += n;
        }
    }

    /// ハイライトにフォントの指定 (nvim_set_hl の font) があれば、このレイアウト全体をそのフォントにする。
    /// 入っていないフォントなら本文のフォントのまま。字幅が桁と合わないフォントは、描く側が桁ごとに置き直す
    unsafe fn apply_hl_font(&self, layout: &IDWriteTextLayout, attr: &crate::grid::HlAttr, len: usize) {
        if let Some(name) = attr.font.as_deref().filter(|n| self.font_exists(n)) {
            let _ = layout.SetFontFamilyName(PCWSTR(to_wide(name).as_ptr()), DWRITE_TEXT_RANGE { startPosition: 0, length: len as u32 });
        }
    }

    /// 合字にする機能 (liga・clig・calt・dlig) を、このレイアウトでは切る
    fn no_ligatures(&self, layout: &IDWriteTextLayout, len: u32) {
        unsafe {
            let Ok(t) = self.dw.CreateTypography() else { return };
            for tag in [DWRITE_FONT_FEATURE_TAG_STANDARD_LIGATURES, DWRITE_FONT_FEATURE_TAG_CONTEXTUAL_LIGATURES, DWRITE_FONT_FEATURE_TAG_CONTEXTUAL_ALTERNATES, DWRITE_FONT_FEATURE_TAG_DISCRETIONARY_LIGATURES] {
                let _ = t.AddFontFeature(DWRITE_FONT_FEATURE { nameTag: tag, parameter: 0 });
            }
            let _ = layout.SetTypography(&t, DWRITE_TEXT_RANGE { startPosition: 0, length: len });
        }
    }

    fn ensure_rt(&mut self, hwnd: HWND, w: u32, h: u32) -> windows::core::Result<()> {
        unsafe {
            if self.rt.is_none() {
                let props = D2D1_RENDER_TARGET_PROPERTIES {
                    dpiX: 96.0,
                    dpiY: 96.0,
                    ..Default::default()
                };
                let hprops = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                    hwnd,
                    pixelSize: D2D_SIZE_U { width: w.max(1), height: h.max(1) },
                    presentOptions: D2D1_PRESENT_OPTIONS_NONE,
                };
                let rt = self.d2d.CreateHwndRenderTarget(&props, &hprops)?;
                rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE);
                let brush = rt.CreateSolidColorBrush(&color(Rgb(0)), None)?;
                self.rt = Some(rt);
                self.brush = Some(brush);
            } else {
                let rt = self.rt.as_ref().unwrap();
                let cur = rt.GetPixelSize();
                if cur.width != w || cur.height != h {
                    rt.Resize(&D2D_SIZE_U { width: w.max(1), height: h.max(1) })?;
                }
            }
        }
        Ok(())
    }

    /// cells 桁ぶんの波線。1 桁で 1 周期とし、桁の境目は必ず山 (傾き 0) にするので、
    /// 属性の違うセルが隣り合っても波がつながる
    unsafe fn draw_curl(&self, rt: &ID2D1HwndRenderTarget, brush: &ID2D1SolidColorBrush, lm: &LineMetrics, x0: f32, y: f32, cells: usize) -> windows::core::Result<()> {
        let (top, bottom) = lm.curl();
        let (top, bottom) = (y + top, y + bottom);
        let half = self.cell_w / 2.0;
        // 半周期の余弦を 3 次ベジェで近似するときの制御点までの距離
        let k = half * 0.3642;
        let geo = self.d2d.CreatePathGeometry()?;
        let sink = geo.Open()?;
        sink.BeginFigure(D2D_POINT_2F { x: x0, y: top }, D2D1_FIGURE_BEGIN_HOLLOW);
        for i in 0..cells * 2 {
            let x = x0 + i as f32 * half;
            let (from, to) = if i % 2 == 0 { (top, bottom) } else { (bottom, top) };
            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                point1: D2D_POINT_2F { x: x + k, y: from },
                point2: D2D_POINT_2F { x: x + half - k, y: to },
                point3: D2D_POINT_2F { x: x + half, y: to },
            });
        }
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        sink.Close()?;
        rt.DrawGeometry(&geo, brush, lm.t, None);
        Ok(())
    }

    /// 画面全体を描画する。preedit は IME 未確定文字列。
    /// bars: ウィンドウごとのスクロールバー。
    pub fn paint(
        &mut self,
        hwnd: HWND,
        w: u32,
        h: u32,
        grid: &Grid,
        preedit: &str,
        bars: &[Bar],
        tabbar: &TabBar,
        sel: Option<((i64, i64), (i64, i64))>,
        notice: &[&str],
    ) {
        self.poll_fallback(hwnd);
        if self.ensure_rt(hwnd, w, h).is_err() {
            return;
        }
        let rt = self.rt.clone().unwrap();
        let brush = self.brush.clone().unwrap();
        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&color(grid.default_bg)));
            let cw = self.cell_w;
            let ch = self.cell_h;
            let lines = LineMetrics::new(self.font.pt * self.dpi / 72.0, ch, self.baseline);

            // タブバー (グリッドの上、tabbar.h px)
            self.paint_tabbar(&rt, &brush, grid, w as f32, tabbar);
            // 以降のグリッド描画はタブバーの分だけ下へずらす
            rt.SetTransform(&windows::Foundation::Numerics::Matrix3x2::translation(0.0, tabbar.h));
            let h = h.saturating_sub(tabbar.h as u32);

            // 同じ hl の連続セルをまとめて描く。行ごとに、先に背景を全部塗ってから文字を描く
            // (1 桁に収まらない字形 (全角幅の改行マークなど) の右半分を、隣の背景で消さないため)
            self.paint_rows(&rt, &brush, grid, &lines, tabbar.h, 0..grid.rows);

            // モードレス選択: 前景色を半透明で重ねる
            if let Some(((r0, c0), (r1, c1))) = sel {
                let mut col = color(grid.default_fg);
                col.a = 0.35;
                brush.SetColor(&col);
                for r in r0..=r1 {
                    let from = if r == r0 { c0 } else { 0 } as f32;
                    let to = if r == r1 { (c1 + 1) as f32 } else { grid.cols as f32 };
                    let y = r as f32 * ch;
                    rt.FillRectangle(&D2D_RECT_F { left: from * cw, top: y, right: to * cw, bottom: y + ch }, &brush);
                }
            }

            // 'visualbell': 画面全体に前景色を薄く重ねて光らせる
            if grid.flash {
                let mut col = color(grid.default_fg);
                col.a = 0.3;
                brush.SetColor(&col);
                rt.FillRectangle(&D2D_RECT_F { left: 0.0, top: 0.0, right: w as f32, bottom: h as f32 }, &brush);
            }

            // カーソル
            let (crow, ccol) = grid.cursor;
            // ハイライトの blend が 100 のカーソルは、見えないカーソル (プラグインがカーソルを隠すのに使う)
            let clear = grid.current_mode().map(|m| m.attr_id).filter(|id| *id != 0).is_some_and(|id| grid.attr(id).blend == Some(100));
            if !grid.busy && !grid.cursor_hidden && !clear && crow < grid.rows && ccol < grid.cols && preedit.is_empty() {
                let cell = &grid.cells[crow][ccol];
                let mode = grid.current_mode();
                let shape = mode.map(|m| m.shape.as_str()).unwrap_or("block");
                let pct = mode.map(|m| m.cell_percentage).unwrap_or(100).max(1) as f32 / 100.0;
                let attr_id = mode.map(|m| m.attr_id).unwrap_or(0);
                let (cfg, cbg) = if attr_id != 0 {
                    let (f, b, _, _) = grid.colors(attr_id);
                    (f, b)
                } else {
                    let (f, b, _, _) = grid.colors(cell.hl);
                    (b, f)
                };
                let x = ccol as f32 * cw;
                let y = crow as f32 * ch;
                let wide_cell = ccol + 1 < grid.cols && grid.cells[crow][ccol + 1].text.is_empty();
                let cell_px = if wide_cell { cw * 2.0 } else { cw };
                let rect = match shape {
                    "vertical" => D2D_RECT_F { left: x, top: y, right: x + (cw * pct).max(1.0), bottom: y + ch },
                    "horizontal" => D2D_RECT_F { left: x, top: y + ch - (ch * pct).max(1.0), right: x + cell_px, bottom: y + ch },
                    _ => D2D_RECT_F { left: x, top: y, right: x + cell_px, bottom: y + ch },
                };
                brush.SetColor(&color(cbg));
                rt.FillRectangle(&rect, &brush);
                if shape == "block" && !cell.text.trim().is_empty() {
                    let wide: Vec<u16> = cell.text.encode_utf16().collect();
                    let row = &grid.cells[crow];
                    let (_, _, _, cattr) = grid.colors(cell.hl);
                    let fi = (cattr.bold as usize) | ((cattr.italic as usize) << 1);
                    if let Ok(layout) = self.dw.CreateTextLayout(&wide, &self.formats[fi], cell_px + cw * 8.0, ch) {
                        self.apply_hl_font(&layout, &cattr, wide.len());
                        self.apply_wide(&layout, row, ccol, ccol + 1);
                        // 本文と同じ大きさ・位置で描く (桁からはみ出す字形は、本文と同じだけ縮めるか、はみ出させる)。
                        // 色を変えるのはカーソルの四角の中だけ。カーソルが載っても字の大きさを変えない
                        let mut gm = DWRITE_TEXT_METRICS::default();
                        let _ = layout.GetMetrics(&mut gm);
                        let gw = gm.widthIncludingTrailingWhitespace;
                        // 何も描かれない文字は、本文と同じく □ にする
                        let (layout, gw) = self.tofu_for(&cell.text, &layout, gw, cell_px + cw * 8.0, fi).unwrap_or((layout, gw));
                        let mut avail = cell_px;
                        let joins = joins_cells(&cell.text);
                        if gw > avail + 0.5 && !joins {
                            let after = ccol + if wide_cell { 2 } else { 1 };
                            let need = ((gw - avail) / cw).ceil() as usize;
                            let free = (after..after + need).take_while(|&k| k >= row.len() || row[k].text == " ").count();
                            avail += free as f32 * cw;
                        }
                        brush.SetColor(&color(cfg));
                        rt.PushAxisAlignedClip(&rect, D2D1_ANTIALIAS_MODE_ALIASED);
                        if gw > avail + 0.5 {
                            let (gx, s) = if joins { (x, avail / gw) } else { fit_glyph(&layout, cell_px + cw * 8.0, x, avail, gw) };
                            rt.SetTransform(&windows::Foundation::Numerics::Matrix3x2 { M11: s, M12: 0.0, M21: 0.0, M22: 1.0, M31: gx * (1.0 - s), M32: tabbar.h });
                            rt.DrawTextLayout(D2D_POINT_2F { x: gx, y }, &layout, &brush, TEXT_COLOR);
                            rt.SetTransform(&windows::Foundation::Numerics::Matrix3x2::translation(0.0, tabbar.h));
                        } else {
                            rt.DrawTextLayout(D2D_POINT_2F { x, y }, &layout, &brush, TEXT_COLOR);
                        }
                        rt.PopAxisAlignedClip();
                    }
                }
            }

            // IME 未確定文字列をカーソル位置にインライン表示
            if !preedit.is_empty() && crow < grid.rows {
                let x = ccol as f32 * cw;
                let y = crow as f32 * ch;
                let wide: Vec<u16> = preedit.encode_utf16().collect();
                if let Ok(layout) = self.dw.CreateTextLayout(&wide, &self.formats[0], 100000.0, ch) {
                    let mut m = DWRITE_TEXT_METRICS::default();
                    let _ = layout.GetMetrics(&mut m);
                    let pw = m.widthIncludingTrailingWhitespace;
                    brush.SetColor(&color(grid.default_bg));
                    rt.FillRectangle(&D2D_RECT_F { left: x, top: y, right: x + pw, bottom: y + ch }, &brush);
                    brush.SetColor(&color(grid.default_fg));
                    rt.DrawTextLayout(D2D_POINT_2F { x, y }, &layout, &brush, TEXT_COLOR);
                    let uy = y + ch - 1.5;
                    rt.FillRectangle(&D2D_RECT_F { left: x, top: uy, right: x + pw, bottom: uy + 1.0 }, &brush);
                }
            }

            // スクロールバー: bars の座標はクライアント座標なので、グリッド用の平行移動を戻してから描く。
            // トラックはグリッド右端から窓の右端まで (列数の切り捨てで余った px も吸収する)。
            rt.SetTransform(&windows::Foundation::Numerics::Matrix3x2::identity());
            let x0 = grid.cols as f32 * cw;
            let track = blend(grid.default_bg, grid.default_fg, 0.08);
            // トラックはつまみの幅 (SCROLLBAR_W) だけ。列数の端数は背景色で塗り、バーが広く見えないようにする
            brush.SetColor(&color(grid.default_bg));
            rt.FillRectangle(&D2D_RECT_F { left: x0, top: tabbar.h, right: w as f32, bottom: (h as f32) + tabbar.h }, &brush);
            brush.SetColor(&color(track));
            rt.FillRectangle(&D2D_RECT_F { left: x0, top: tabbar.h, right: x0 + SCROLLBAR_W, bottom: (h as f32) + tabbar.h }, &brush);
            for b in bars {
                let inset = 1.0;
                if b.sep {
                    // 区切り列に重ねる場合はその列だけトラック色で塗る。
                    // つかめる状態 (ホバー・幅変更中) なら濃くして、ドラッグで動かせることを見せる
                    let c = if b.sep_hot { blend(grid.default_bg, grid.default_fg, 0.30) } else { track };
                    brush.SetColor(&color(c));
                    rt.FillRectangle(&D2D_RECT_F { left: b.x, top: b.y, right: b.x + b.w, bottom: b.y + b.h }, &brush);
                    if !b.scrollable {
                        // スクロールの要らない窓の区切りにはつまみを描かない (全体が幅変更のつかみ)
                        continue;
                    }
                }
                let thumb = blend(grid.default_bg, grid.default_fg, if b.hover { 0.55 } else { 0.35 });
                brush.SetColor(&color(thumb));
                let r = (b.w / 2.0 - inset).max(1.0);
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F { left: b.x + inset, top: b.y + b.thumb_y, right: b.x + b.w - inset, bottom: b.y + b.thumb_y + b.thumb_h },
                        radiusX: r,
                        radiusY: r,
                    },
                    &brush,
                );
            }

            rt.SetTransform(&windows::Foundation::Numerics::Matrix3x2::identity());
            self.paint_pum(&rt, &brush, grid, tabbar.h);
            self.paint_pum_info(&rt, &brush, grid, &lines, tabbar.h);
            self.paint_tab_tip(&rt, &brush, grid, w as f32, tabbar);
            self.paint_notice(&rt, &brush, grid, w as f32, (h as f32) + tabbar.h, notice);
            if rt.EndDraw(None, None).is_err() {
                self.rt = None;
                self.brush = None;
            }
        }
    }
}

impl Renderer {
    unsafe fn paint_tabbar(&self, rt: &ID2D1HwndRenderTarget, brush: &ID2D1SolidColorBrush, grid: &Grid, w: f32, tb: &TabBar) {
        let bg = grid.default_bg;
        let fg = grid.default_fg;
        let bar = blend(bg, fg, 0.10);
        brush.SetColor(&color(bar));
        rt.FillRectangle(&D2D_RECT_F { left: 0.0, top: 0.0, right: w, bottom: tb.h }, brush);
        let pad_top = 4.0;
        let radius = 6.0;
        let rh = tb.row_h;
        for t in &tb.tabs {
            // 上だけ角丸: 下へはみ出した角丸矩形を段の範囲でクリップする
            rt.PushAxisAlignedClip(&D2D_RECT_F { left: t.x0, top: t.y0, right: t.x1, bottom: t.y1 }, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            let fill = if t.active { bg } else if t.hover { blend(bar, fg, 0.16) } else { blend(bar, fg, 0.05) };
            brush.SetColor(&color(fill));
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F { left: t.x0, top: t.y0 + pad_top, right: t.x1, bottom: t.y1 + radius },
                    radiusX: radius,
                    radiusY: radius,
                },
                brush,
            );
            rt.PopAxisAlignedClip();
            // 番号: 左上に小さく、タブの上辺から少し飛び出す
            let num: Vec<u16> = t.number.to_string().encode_utf16().collect();
            let mut num_w = 0.0;
            if let Ok(nl) = self.dw.CreateTextLayout(&num, &self.small, 100.0, rh) {
                let mut nm = DWRITE_TEXT_METRICS::default();
                let _ = nl.GetMetrics(&mut nm);
                num_w = nm.widthIncludingTrailingWhitespace;
                brush.SetColor(&color(blend(bar, fg, if t.active { 0.85 } else { 0.5 })));
                rt.DrawTextLayout(D2D_POINT_2F { x: t.x0 + 6.0, y: t.y0 + 1.0 }, &nl, brush, TEXT_COLOR);
            }
            // 名前 (番号と × の分を空けて切り詰め)
            let text_x0 = t.x0 + 6.0 + num_w + 4.0;
            let text_x1 = t.x1 - 26.0;
            let wide: Vec<u16> = t.name.encode_utf16().collect();
            if let Ok(layout) = self.dw.CreateTextLayout(&wide, &self.formats[0], (text_x1 - text_x0).max(1.0), self.cell_h) {
                let _ = layout.SetTrimming(
                    &DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 },
                    None,
                );
                brush.SetColor(&color(if t.active { fg } else { blend(bar, fg, 0.6) }));
                let ty = t.y0 + pad_top + ((rh - pad_top) - self.cell_h) / 2.0 + 1.0;
                rt.DrawTextLayout(D2D_POINT_2F { x: text_x0, y: ty }, &layout, brush, TEXT_CLIP);
            }
            // 閉じる ×
            let cx = t.x1 - 15.0;
            let cy = t.y0 + pad_top + (rh - pad_top) / 2.0;
            if t.close_hover {
                brush.SetColor(&color(blend(bar, fg, 0.3)));
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: cx - 9.0, top: cy - 9.0, right: cx + 9.0, bottom: cy + 9.0 }, radiusX: 4.0, radiusY: 4.0 },
                    brush,
                );
            }
            brush.SetColor(&color(blend(bar, fg, if t.close_hover { 0.95 } else if t.active { 0.7 } else { 0.45 })));
            let d = 3.5;
            rt.DrawLine(D2D_POINT_2F { x: cx - d, y: cy - d }, D2D_POINT_2F { x: cx + d, y: cy + d }, brush, 1.2, None);
            rt.DrawLine(D2D_POINT_2F { x: cx - d, y: cy + d }, D2D_POINT_2F { x: cx + d, y: cy - d }, brush, 1.2, None);
        }
        // 新規タブ +
        let (px0, px1) = tb.plus;
        let py = tb.plus_y;
        let cx = (px0 + px1) / 2.0;
        let cy = py + pad_top + (rh - pad_top) / 2.0;
        if tb.plus_hover {
            brush.SetColor(&color(blend(bar, fg, 0.16)));
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: px0, top: py + pad_top + 2.0, right: px1, bottom: py + rh - 2.0 }, radiusX: 4.0, radiusY: 4.0 },
                brush,
            );
        }
        brush.SetColor(&color(blend(bar, fg, if tb.plus_hover { 0.9 } else { 0.6 })));
        let d = 5.0;
        rt.DrawLine(D2D_POINT_2F { x: cx - d, y: cy }, D2D_POINT_2F { x: cx + d, y: cy }, brush, 1.4, None);
        rt.DrawLine(D2D_POINT_2F { x: cx, y: cy - d }, D2D_POINT_2F { x: cx, y: cy + d }, brush, 1.4, None);
        // ドラッグ中のタブの挿入位置
        if let Some((x, y0, y1)) = tb.drop_mark {
            brush.SetColor(&color(fg));
            rt.FillRectangle(&D2D_RECT_F { left: x - 1.5, top: y0 + pad_top, right: x + 1.5, bottom: y1 - 2.0 }, brush);
        }
    }

    /// ホバー中のタブのフルパスを、そのタブの下にポップアップで描く (グリッドの上に重ねる)
    pub unsafe fn paint_tab_tip(&self, rt: &ID2D1HwndRenderTarget, brush: &ID2D1SolidColorBrush, grid: &Grid, w: f32, tb: &TabBar) {
        let Some(t) = tb.tabs.iter().find(|t| t.tip) else { return };
        let bg = grid.default_bg;
        let fg = grid.default_fg;
        let pad = 6.0;
        let wide: Vec<u16> = t.full.encode_utf16().collect();
        let Ok(layout) = self.dw.CreateTextLayout(&wide, &self.formats[0], 100000.0, self.cell_h) else { return };
        let mut m = DWRITE_TEXT_METRICS::default();
        let _ = layout.GetMetrics(&mut m);
        let tw = m.widthIncludingTrailingWhitespace + pad * 2.0;
        let th = self.cell_h + pad * 2.0;
        // タブの左端に合わせ、窓の右端からはみ出すなら左へ寄せる
        let x0 = t.x0.min(w - tw - 4.0).max(0.0);
        let y0 = t.y1 + 2.0;
        let rect = D2D_RECT_F { left: x0, top: y0, right: x0 + tw, bottom: y0 + th };
        brush.SetColor(&color(blend(bg, fg, 0.12)));
        rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect, radiusX: 4.0, radiusY: 4.0 }, brush);
        brush.SetColor(&color(blend(bg, fg, 0.35)));
        rt.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect, radiusX: 4.0, radiusY: 4.0 }, brush, 1.0, None);
        brush.SetColor(&color(fg));
        rt.DrawTextLayout(D2D_POINT_2F { x: x0 + pad, y: y0 + pad }, &layout, brush, TEXT_CLIP);
    }
}

impl Renderer {
    /// 補完メニュー (ext_popupmenu) を、角を丸めた枠で描く。位置と大きさは Pum が文字のマス目で決めてある
    /// グリッドの行 (rows) を描く。先に背景を全部塗ってから文字を描く。top はタブバーの高さ (字形を縮めるときの変換に使う)
    unsafe fn paint_rows(&self, rt: &ID2D1HwndRenderTarget, brush: &ID2D1SolidColorBrush, grid: &Grid, lines: &LineMetrics, top: f32, rows: std::ops::Range<usize>) {
        let (cw, ch) = (self.cell_w, self.cell_h);
        // 切り出す前と同じ書き方 (&rt, &brush) のまま使えるよう、参照ではなく値として持つ
        let (rt, brush) = (rt.clone(), brush.clone());
        for (r, row) in grid.cells.iter().enumerate().skip(rows.start).take(rows.len()) {
            let y = r as f32 * ch;
            for pass in 0..2 {
            let mut c = 0;
            while c < row.len() {
                let hl = row[c].hl;
                let start = c;
                let mut text = String::new();
                while c < row.len() && row[c].hl == hl {
                    text.push_str(&row[c].text);
                    c += 1;
                }
                let (fg, bg, sp, attr) = grid.colors(hl);
                let x0 = start as f32 * cw;
                let x1 = c as f32 * cw;
                if pass == 0 {
                    if bg != grid.default_bg {
                        brush.SetColor(&color(bg));
                        rt.FillRectangle(&D2D_RECT_F { left: x0, top: y, right: x1, bottom: y + ch }, &brush);
                    }
                    continue;
                }
                if !text.trim().is_empty() {
                    let fi = (attr.bold as usize) | ((attr.italic as usize) << 1);
                    let wide: Vec<u16> = text.encode_utf16().collect();
                    if let Ok(layout) = self.dw.CreateTextLayout(&wide, &self.formats[fi], x1 - x0 + cw, ch) {
                        self.apply_hl_font(&layout, &attr, wide.len());
                        self.apply_wide(&layout, row, start, c);
                        if !self.ligatures {
                            self.no_ligatures(&layout, wide.len() as u32);
                        }
                        brush.SetColor(&color(fg));
                        // 太字・斜体はフォントによって字幅が通常と違い、1 本で描くと右へずれて
                        // 最後の文字が切れる。実測幅がセル幅×文字数と合わないときは 1 セルずつ置く
                        let mut m = DWRITE_TEXT_METRICS::default();
                        let _ = layout.GetMetrics(&mut m);
                        let expected = (c - start) as f32 * cw;
                        let mut off_grid = (m.widthIncludingTrailingWhitespace - expected).abs() > 0.5;
                        // 字幅が桁の幅より少し狭いだけのフォント (桁の幅は字幅を切り上げた整数) は、
                        // 字間を均等に広げて 1 本のまま描く。1 文字ずつ置くと合字 (=> など) にならない
                        if off_grid && text.is_ascii() && wide.len() == c - start {
                            let gap = (expected - m.widthIncludingTrailingWhitespace) / wide.len() as f32;
                            if gap > 0.0 && gap < 1.0 {
                                if let Ok(l1) = layout.cast::<IDWriteTextLayout1>() {
                                    let all = DWRITE_TEXT_RANGE { startPosition: 0, length: wide.len() as u32 };
                                    let _ = l1.SetCharacterSpacing(0.0, gap, 0.0, all);
                                    let _ = layout.GetMetrics(&mut m);
                                    off_grid = (m.widthIncludingTrailingWhitespace - expected).abs() > 0.5;
                                    if off_grid {
                                        let _ = l1.SetCharacterSpacing(0.0, 0.0, 0.0, all);
                                    }
                                }
                            }
                        }
                        if off_grid {
                            let mut i = start;
                            while i < c {
                                let cell = &row[i];
                                if !cell.text.is_empty() && !cell.text.trim().is_empty() {
                                    let wide_cell = i + 1 < row.len() && row[i + 1].text.is_empty();
                                    let span = if wide_cell { 2.0 } else { 1.0 };
                                    let cw16: Vec<u16> = cell.text.encode_utf16().collect();
                                    if let Ok(l) = self.dw.CreateTextLayout(&cw16, &self.formats[fi], cw * (span + 8.0), ch) {
                                        self.apply_hl_font(&l, &attr, cw16.len());
                                        self.apply_wide(&l, row, i, i + 1);
                                        // nvim が割り当てた桁より字形が広い文字 (フォントが全角幅で持っている記号や、
                                        // 代替フォントの文字)。後ろが空白ならそのままはみ出して描き、文字が続くなら
                                        // 桁に収まるよう横に縮める (隣の文字と重ねない)
                                        let mut gm = DWRITE_TEXT_METRICS::default();
                                        let _ = l.GetMetrics(&mut gm);
                                        let avail = cw * span;
                                        let gw = gm.widthIncludingTrailingWhitespace;
                                        let (l, gw) = self.tofu_for(&cell.text, &l, gw, cw * (span + 8.0), fi).unwrap_or((l, gw));
                                        let x = i as f32 * cw;
                                        // 後ろに続く空白のぶんまでは、はみ出してよい
                                        let joins = joins_cells(&cell.text);
                                        let avail = if gw > avail + 0.5 && !joins {
                                            let after = i + span as usize;
                                            let need = ((gw - avail) / cw).ceil() as usize;
                                            let free = (after..after + need).take_while(|&k| k >= row.len() || row[k].text == " ").count();
                                            avail + free as f32 * cw
                                        } else {
                                            avail
                                        };
                                        let squeeze = gw > avail + 0.5;
                                        if squeeze {
                                            let (gx, s) = if joins { (x, avail / gw) } else { fit_glyph(&l, cw * (span + 8.0), x, avail, gw) };
                                            rt.SetTransform(&windows::Foundation::Numerics::Matrix3x2 { M11: s, M12: 0.0, M21: 0.0, M22: 1.0, M31: gx * (1.0 - s), M32: top });
                                            rt.DrawTextLayout(D2D_POINT_2F { x: gx, y }, &l, &brush, TEXT_COLOR);
                                            rt.SetTransform(&windows::Foundation::Numerics::Matrix3x2::translation(0.0, top));
                                        } else {
                                            rt.DrawTextLayout(D2D_POINT_2F { x, y }, &l, &brush, TEXT_CLIP);
                                        }
                                    }
                                }
                                i += 1;
                            }
                        } else {
                            rt.DrawTextLayout(
                                D2D_POINT_2F { x: x0, y },
                                &layout,
                                &brush,
                                TEXT_CLIP,
                            );
                        }
                    }
                }
                if let Some(kind) = attr.underline {
                    brush.SetColor(&color(sp));
                    if kind == Underline::Curl {
                        let _ = self.draw_curl(&rt, &brush, &lines, x0, y, c - start);
                    }
                    for (left, top, right, bottom) in lines.rects(kind, x0, x1) {
                        rt.FillRectangle(&D2D_RECT_F { left, top: y + top, right, bottom: y + bottom }, &brush);
                    }
                }
                if attr.overline {
                    brush.SetColor(&color(fg));
                    rt.FillRectangle(&D2D_RECT_F { left: x0, top: y, right: x1, bottom: y + 1.0 }, &brush);
                }
                if attr.strikethrough {
                    brush.SetColor(&color(fg));
                    let sy = y + ch * 0.55;
                    rt.FillRectangle(&D2D_RECT_F { left: x0, top: sy, right: x1, bottom: sy + 1.0 }, &brush);
                }
            }
            }
        }
    }

    /// 補完メニューの候補の説明 (nvim の説明の窓) を、補完メニューと同じ浮き出しとして、その手前に描き直す。
    /// 中身は nvim がグリッドに描いたものをそのまま使うので、色付けは nvim のまま
    unsafe fn paint_pum_info(&self, rt: &ID2D1HwndRenderTarget, brush: &ID2D1SolidColorBrush, grid: &Grid, lines: &LineMetrics, top: f32) {
        let Some((row, col, width, height)) = grid.pum_info else { return };
        if grid.pum.is_none() || width == 0 || height == 0 || row + height > grid.rows || col + width > grid.cols {
            return;
        }
        let (cw, ch) = (self.cell_w, self.cell_h);
        let (fg, bg, ..) = grid.colors(grid.cells[row][col].hl);
        let inner = D2D_RECT_F { left: col as f32 * cw, top: row as f32 * ch, right: (col + width) as f32 * cw, bottom: (row + height) as f32 * ch };
        // 文字が枠に触れないよう、左右に半桁ぶん広げる
        let pad = (cw * 0.5).round();
        let rect = D2D_RECT_F { left: inner.left - pad, top: top + inner.top - 3.0, right: inner.right + pad, bottom: top + inner.bottom + 3.0 };
        let round = |r: D2D_RECT_F, radius: f32| D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius };
        for (grow, alpha) in [(3.0, 0.10), (1.5, 0.16)] {
            brush.SetColor(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: alpha });
            rt.FillRoundedRectangle(&round(D2D_RECT_F { left: rect.left - grow, top: rect.top - grow + 2.0, right: rect.right + grow, bottom: rect.bottom + grow + 2.0 }, 6.0 + grow), brush);
        }
        brush.SetColor(&color(bg));
        rt.FillRoundedRectangle(&round(rect, 6.0), brush);
        rt.SetTransform(&windows::Foundation::Numerics::Matrix3x2::translation(0.0, top));
        rt.PushAxisAlignedClip(&inner, D2D1_ANTIALIAS_MODE_ALIASED);
        self.paint_rows(rt, brush, grid, lines, top, row..row + height);
        rt.PopAxisAlignedClip();
        rt.SetTransform(&windows::Foundation::Numerics::Matrix3x2::identity());
        brush.SetColor(&color(blend(bg, fg, 0.3)));
        let h = 0.5;
        rt.DrawRoundedRectangle(&round(D2D_RECT_F { left: rect.left + h, top: rect.top + h, right: rect.right - h, bottom: rect.bottom - h }, 6.0), brush, 1.0, None);
    }

    unsafe fn paint_pum(&self, rt: &ID2D1HwndRenderTarget, brush: &ID2D1SolidColorBrush, grid: &Grid, top: f32) {
        let Some(p) = &grid.pum else { return };
        if p.height == 0 {
            return;
        }
        let (cw, ch) = (self.cell_w, self.cell_h);
        let (fg, bg) = grid.pmenu_colors("Pmenu").unwrap_or((grid.default_fg, blend(grid.default_bg, grid.default_fg, 0.12)));
        let (sel_fg, sel_bg) = grid.pmenu_colors("PmenuSel").unwrap_or((bg, fg));
        // 種類と説明の色。色テーマが決めていなければ、語の色を背景へ寄せて控えめにする
        let dim = |name: &str, base: (Rgb, Rgb)| grid.pmenu_colors(name).map(|c| c.0).filter(|c| *c != base.0).unwrap_or(blend(base.0, base.1, 0.35));
        let side = [(dim("PmenuKind", (fg, bg)), dim("PmenuKindSel", (sel_fg, sel_bg))), (dim("PmenuExtra", (fg, bg)), dim("PmenuExtraSel", (sel_fg, sel_bg)))];
        let rect = D2D_RECT_F { left: p.col as f32 * cw, top: top + p.row as f32 * ch, right: (p.col + p.width) as f32 * cw, bottom: top + (p.row + p.height) as f32 * ch };
        let round = |r: D2D_RECT_F, radius: f32| D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius };
        // 影
        for (grow, alpha) in [(3.0, 0.10), (1.5, 0.16)] {
            brush.SetColor(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: alpha });
            rt.FillRoundedRectangle(&round(D2D_RECT_F { left: rect.left - grow, top: rect.top - grow + 2.0, right: rect.right + grow, bottom: rect.bottom + grow + 2.0 }, 6.0 + grow), brush);
        }
        // 'pumblend' のぶんだけ、下の文字を透かす (文字は透かさない)
        brush.SetColor(&D2D1_COLOR_F { a: grid.pum_alpha(false), ..color(bg) });
        rt.FillRoundedRectangle(&round(rect, 6.0), brush);
        rt.PushAxisAlignedClip(&rect, D2D1_ANTIALIAS_MODE_ALIASED);
        let text = |s: &str, x: f32, y: f32, cells: usize, c: Rgb| {
            if s.is_empty() || cells == 0 {
                return;
            }
            let wide: Vec<u16> = s.encode_utf16().collect();
            if let Ok(l) = self.dw.CreateTextLayout(&wide, &self.formats[0], cells as f32 * cw, ch) {
                let _ = l.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                brush.SetColor(&color(c));
                rt.DrawTextLayout(D2D_POINT_2F { x, y }, &l, brush, TEXT_CLIP);
            }
        };
        let bar = p.items.len() > p.height;
        // 列の幅。枠が画面より狭くなったときは、語の列から順に入るだけ使う
        let mut left = p.width.saturating_sub(2 + bar as usize);
        let cols: Vec<usize> = p.widths.iter().map(|w| { let n = (*w).min(left); left = left.saturating_sub(n + 1); n }).collect();
        for (k, item) in p.items.iter().enumerate().skip(p.top).take(p.height) {
            let y = rect.top + (k - p.top) as f32 * ch;
            let on = k as i64 == p.selected;
            if on {
                brush.SetColor(&D2D1_COLOR_F { a: grid.pum_alpha(true), ..color(sel_bg) });
                rt.FillRoundedRectangle(&round(D2D_RECT_F { left: rect.left + 2.0, top: y, right: rect.right - 2.0, bottom: y + ch }, 4.0), brush);
            }
            let mut x = rect.left + cw;
            text(&item.word, x, y, cols[0], if on { sel_fg } else { fg });
            x += (cols[0] + 1) as f32 * cw;
            for (i, s) in [&item.kind, &item.menu].into_iter().enumerate() {
                if p.widths[i + 1] > 0 {
                    text(s, x, y, cols[i + 1], if on { side[i].1 } else { side[i].0 });
                    x += (cols[i + 1] + 1) as f32 * cw;
                }
            }
        }
        if bar {
            // スクロールバー: 見えている範囲を、右端の細いつまみで示す
            let h = rect.bottom - rect.top - 8.0;
            let n = p.items.len() as f32;
            let (y0, y1) = (rect.top + 4.0 + h * p.top as f32 / n, rect.top + 4.0 + h * (p.top + p.height) as f32 / n);
            brush.SetColor(&color(grid.pmenu_colors("PmenuThumb").map(|c| c.1).filter(|c| *c != bg).unwrap_or(blend(bg, fg, 0.4))));
            rt.FillRoundedRectangle(&round(D2D_RECT_F { left: rect.right - 6.0, top: y0, right: rect.right - 3.0, bottom: y1.max(y0 + 6.0) }, 1.5), brush);
        }
        rt.PopAxisAlignedClip();
        // 枠の線は、選んだ行の色を少し混ぜる
        brush.SetColor(&color(blend(bg, if sel_bg != bg { sel_bg } else { fg }, 0.6)));
        let h = 0.5;
        rt.DrawRoundedRectangle(&round(D2D_RECT_F { left: rect.left + h, top: rect.top + h, right: rect.right - h, bottom: rect.bottom - h }, 6.0), brush, 1.0, None);
    }

    /// 窓の中央に、枠で囲んだお知らせ (起動中の表示など) を描く。lines が空なら何もしない
    unsafe fn paint_notice(&self, rt: &ID2D1HwndRenderTarget, brush: &ID2D1SolidColorBrush, grid: &Grid, w: f32, h: f32, lines: &[&str]) {
        if lines.is_empty() {
            return;
        }
        let (bg, fg) = (grid.default_bg, grid.default_fg);
        let pad = 14.0;
        let layouts: Vec<_> = lines
            .iter()
            .filter_map(|l| {
                let wide: Vec<u16> = l.encode_utf16().collect();
                let layout = self.dw.CreateTextLayout(&wide, &self.formats[0], 100000.0, self.cell_h).ok()?;
                let mut m = DWRITE_TEXT_METRICS::default();
                let _ = layout.GetMetrics(&mut m);
                Some((layout, m.widthIncludingTrailingWhitespace))
            })
            .collect();
        let tw = layouts.iter().map(|l| l.1).fold(0.0f32, f32::max) + pad * 2.0;
        let th = self.cell_h * layouts.len() as f32 + pad * 2.0;
        let x0 = ((w - tw) / 2.0).max(0.0);
        let y0 = ((h - th) / 2.0).max(0.0);
        let rect = D2D_RECT_F { left: x0, top: y0, right: x0 + tw, bottom: y0 + th };
        brush.SetColor(&color(blend(bg, fg, 0.08)));
        rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect, radiusX: 6.0, radiusY: 6.0 }, brush);
        brush.SetColor(&color(blend(bg, fg, 0.30)));
        rt.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect, radiusX: 6.0, radiusY: 6.0 }, brush, 1.0, None);
        for (i, (layout, _)) in layouts.iter().enumerate() {
            // 2 行目以降 (補足) は薄く
            brush.SetColor(&color(if i == 0 { fg } else { blend(bg, fg, 0.65) }));
            let y = y0 + pad + self.cell_h * i as f32;
            rt.DrawTextLayout(D2D_POINT_2F { x: x0 + pad, y }, layout, brush, TEXT_COLOR);
        }
    }
}

pub fn blend(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let ch = |sh: u32| {
        let x = ((a.0 >> sh) & 0xff) as f32;
        let y = ((b.0 >> sh) & 0xff) as f32;
        ((x + (y - x) * t).round() as u32).min(255)
    };
    Rgb((ch(16) << 16) | (ch(8) << 8) | ch(0))
}

#[cfg(test)]
mod line_tests {
    use super::*;

    const KINDS: [Underline; 4] = [Underline::Line, Underline::Double, Underline::Dotted, Underline::Dashed];

    /// 文字の大きさ (px) と、行の高さ・ベースラインの組。ベースラインの下が狭いフォントや行間も含める
    fn cases() -> Vec<LineMetrics> {
        let mut v = Vec::new();
        for px in [8.0f32, 11.0, 16.0, 20.0, 24.0, 32.0, 48.0, 96.0] {
            for below in [0.08f32, 0.2, 0.35] {
                for ls in [0.0, 1.0, 10.0] {
                    let base = (px * 0.85).ceil();
                    v.push(LineMetrics::new(px, base + (px * below).ceil() + ls, base));
                }
            }
        }
        v
    }

    #[test]
    fn lines_stay_inside_the_row() {
        for m in cases() {
            for k in KINDS {
                for (l, t, r, b) in m.rects(k, 30.0, 80.0) {
                    assert!(l >= 30.0 && r <= 80.0 && t >= 0.0 && b <= m.ch && b - t == m.t, "{k:?} {l} {t} {r} {b}");
                    // 画素の境目に合っていて、にじまない
                    assert!([l, t, r, b].iter().all(|v| v.fract() == 0.0), "{k:?}");
                }
            }
            let (top, bottom) = m.curl();
            assert!(top - m.t / 2.0 >= 0.0 && bottom + m.t / 2.0 <= m.ch);
            assert!(bottom - top >= 2.0, "波と分かる高さ");
        }
    }

    #[test]
    fn split_runs_look_the_same_as_one_run() {
        // 塗られる画素の列 (x, 上端) を、1 本で引いたときと桁ごとに分けて引いたときで比べる
        let px = |rs: Vec<(f32, f32, f32, f32)>| {
            let mut v: Vec<(i32, i32)> = rs.iter().flat_map(|r| (r.0 as i32..r.2 as i32).map(|x| (x, r.1 as i32))).collect();
            v.sort();
            v
        };
        for m in cases() {
            for k in KINDS {
                for cw in [5, 8, 9, 13] {
                    let whole = px(m.rects(k, 0.0, (cw * 7) as f32));
                    let split = px((0..7).flat_map(|i| m.rects(k, (cw * i) as f32, (cw * (i + 1)) as f32)).collect());
                    assert_eq!(whole, split, "{k:?} {cw}");
                }
            }
        }
    }
}

#[cfg(test)]
mod fallback_tests {
    use super::*;

    #[test]
    fn uncovered_is_what_is_left() {
        let have = [(10, 20), (30, 40)];
        assert_eq!(uncovered(&[(0, 5)], &have), [(0, 5)]);
        assert_eq!(uncovered(&[(12, 18)], &have), []);
        assert_eq!(uncovered(&[(5, 45)], &have), [(5, 9), (21, 29), (41, 45)]);
        assert_eq!(uncovered(&[(15, 35)], &have), [(21, 29)]);
        assert_eq!(uncovered(&[(20, 21), (40, 41)], &have), [(21, 21), (41, 41)]);
        assert_eq!(uncovered(&[(0, u32::MAX)], &[(0, u32::MAX)]), []);
        assert_eq!(uncovered(&[(3, 4)], &[]), [(3, 4)]);
    }

    #[test]
    fn nothing_drawn_becomes_tofu() {
        let r = Renderer::new(FontSpec { name: "Consolas".into(), pt: 12.0 }, 96.0).unwrap();
        let tofu = |s: &str| unsafe {
            let w: Vec<u16> = s.encode_utf16().collect();
            let l = r.dw.CreateTextLayout(&w, &r.formats[0], 500.0, r.cell_h).unwrap();
            let mut m = DWRITE_TEXT_METRICS::default();
            l.GetMetrics(&mut m).unwrap();
            r.tofu_for(s, &l, m.widthIncludingTrailingWhitespace, 500.0, 0).map(|t| t.1)
        };
        // 見える文字、もともと見えない文字、単独の結合文字は、そのまま
        for s in ["a", "あ", "\u{200B}", "\u{FEFF}", "\u{3000}", "\u{301}"] {
            assert!(tofu(s).is_none(), "{s:?}");
        }
        // 割り当てのない番号は、DirectWrite が □ を出すのでそのまま
        assert!(tofu("\u{378}").is_none());
        // 幅 0 で何も描かれない文字があれば、□ の幅を持つ
        for s in ["\u{18B00}", "\u{13460}", "\u{1B4E}"] {
            if let Some(w) = tofu(s) {
                assert!(w > 1.0, "{s:?}");
            }
        }
    }

    #[test]
    fn cover_merges() {
        let mut have = vec![(10, 20), (30, 40)];
        cover(&mut have, &[(21, 29), (50, 60), (0, 3)]);
        assert_eq!(have, [(0, 3), (10, 40), (50, 60)]);
    }

    #[test]
    fn fallback_is_built() {
        unsafe {
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).unwrap();
            let t = std::time::Instant::now();
            make_fallback(&dw).unwrap();
            println!("make_fallback: {} ms", t.elapsed().as_millis());
        }
    }
}

#[cfg(test)]
mod width_census {
    use super::*;

    /// 調査用: nvim の桁数 (WG_WIDTHS_IN の "コードポイント 桁数" の行) と、実際に描かれる字形の幅を比べる。
    /// cargo test --release --bins width_census -- --ignored
    #[test]
    #[ignore]
    fn compare() {
        let Ok(input) = std::env::var("WG_WIDTHS_IN") else { return };
        let font = std::env::var("WG_FONT").unwrap_or_else(|_| "Myrica M".into());
        let r = Renderer::new(FontSpec { name: font, pt: 12.0 }, 96.0).unwrap();
        let mut out = String::new();
        for line in std::fs::read_to_string(&input).unwrap().lines() {
            let mut it = line.split(' ');
            let cp: u32 = it.next().unwrap().parse().unwrap();
            let nw: u32 = it.next().unwrap().parse().unwrap();
            let Some(ch) = char::from_u32(cp) else { continue };
            let w: Vec<u16> = ch.to_string().encode_utf16().collect();
            let width = unsafe {
                let l = r.dw.CreateTextLayout(&w, &r.formats[0], 1000.0, 1000.0).unwrap();
                let mut m = DWRITE_TEXT_METRICS::default();
                l.GetMetrics(&mut m).unwrap();
                let o = l.GetOverhangMetrics().unwrap();
                // インクの右端 (レイアウト幅 1000 からのはみ出し量で求める) と送り幅の大きいほう
                (m.widthIncludingTrailingWhitespace).max(1000.0 + o.right)
            };
            out.push_str(&format!("{cp} {nw} {:.2}\n", width / r.cell_w));
        }
        std::fs::write(std::env::var("WG_WIDTHS_OUT").unwrap(), out).unwrap();
    }
}
