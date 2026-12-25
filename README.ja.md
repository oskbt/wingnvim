# wingnvim

[![ダウンロード数](https://img.shields.io/github/downloads/oskbt/wingnvim/total)](https://github.com/oskbt/wingnvim/releases)

紹介ページ: <https://oskbt.github.io/wingnvim/ja/>

Windows 用の Neovim GUI フロントエンド。Rust + Win32 + Direct2D で書いた、一枚岩の小さな exe です。

## なぜ作ったか

Mac ユーザー向けには多くの Neovim GUI アプリがある一方で、Windows ユーザーが満足できる GUI 環境はないと感じていました。たとえば、こんなことがしたかったのです。

- スクロールバーのつまみをドラッグしてスクロールしたい。分割したウィンドウごとにスクロールバーがほしい
- 日本語 IME の未確定文字列を、コマンドラインも含めてカーソル位置に表示したい
- 軽くてすぐ起動し、ウィンドウいっぱいに表示したい
- ブラウザのようにタブをドラッグして並べ替えたい

どれも gvim では当たり前にできていたことです。Windows でも気持ちよく Neovim を使いたかったので、自分で作りました。

## できること

- **本物のスクロールバー**: つまみを掴んでドラッグできる。分割ウィンドウごとに、その隣に付く
- **本物のマウス**: ホイール・クリックは `nvim_input_mouse` でマウスイベントとして送る。キーに化けない
- **IME インライン表示**: 挿入モードもコマンドラインも、未確定文字列をカーソル位置に描く (IMM32)
- **ブラウザ風タブバー**: タブ番号付き、ホバーでフルパス表示、入り切らなければ縮めて段を増やす。タブをドラッグして並べ替え、別ウィンドウへ移動、外に落とせば新しいウィンドウ (未保存の変更も undo の履歴ごと持っていく。同じバッファをほかのタブにも表示していれば、そちらは読み取り専用で残り、移した先で保存すると読み直す)、空になったウィンドウは閉じる
- **事前起動 (タスクトレイ待機)**: nvim をプラグイン込みで起動済みの隠れたウィンドウを用意しておき、起動を待たずに開く (下記)
- **単一インスタンス**: ファイルをダブルクリックすると既に開いているウィンドウの新しいタブで開く (`--new-window` で別ウィンドウ)
- **ファイルのドロップ**: 落とした場所のペインで開く
- **Windows のショートカット** (設定でオンにする。既定はオフ): Ctrl+C / Ctrl+X / Ctrl+V / Ctrl+A / Ctrl+Z / Ctrl+Y / Ctrl+S、Shift+矢印での選択、Ctrl+Tab でのタブ切り替えなどを Windows のアプリと同じ意味にする。Vim の mswin.vim が手本。割り当ては `wingnvim.ini` と同じフォルダの `wingnvim-keys.vim` にあり (なければ作る)、書き換えられる。nvim の設定より先に読むので、init.vim に書いた割り当てが勝つ。矩形選択は Ctrl+Q になる
- **モードレス選択**: コマンドライン・メッセージ行、Shift を押しながら、または `'mouse'` を切っているときならどこでも、ドラッグで画面の文字を選び、Ctrl+C でクリップボードにコピーする。nvim が選ばせてくれない文字のための gvim 相当の機能
- **閉じるときの確認**: 変更のあるバッファごとにそのタブへ切り替えて、はい／いいえ／キャンセルのダイアログで訊く
- **タイトルバーの色**: Windows 11 のダークタイトルバーに対応し、カラースキームの背景色に追従
- **`:restart` と `:connect`** (Neovim 0.12 以降): 窓を開いたまま、起動し直した nvim や、名前付きパイプ・`host:port` で指定した別の nvim に繋ぎ替わる。`:connect` で繋いだ窓を閉じても切断するだけで、相手の nvim は未保存の変更ごと動き続ける (終わらせるには `:qa`)
- **SSH で別のマシンを編集** (Neovim 0.13 以降): [wsl-ssh.nvim](https://github.com/oskbt/wsl-ssh.nvim) を入れると、`:connect ssh://host` で窓がそのままリモートの nvim に繋ぎ替わる (下記)。リモートにクリップボードの道具がなくても、`"+` と `"*` は Windows のクリップボードに繋がる
- **補完メニュー**: 候補の一覧を、角を丸めたポップアップとして描く。マウスを乗せた項目が選ばれ、クリックで決まり、ホイールで送れる。`completeopt` に `popup` があれば、選んだ候補の説明もメニューの横に角を丸めて出す (`preview` なら、プレビューウィンドウに出す)。色はカラースキームの `Pmenu` に従い、並べる数は `pumheight` に、透け具合は `pumblend` に従う (設定で切れる)
- **合字**: フォントが持つ合字 (`=>` `!=` `->` など) を描く (設定で切れる)
- **ハイライトの属性**: 点滅する文字 (`blink`) は 0.5 秒ごとに出し消しする。ハイライトごとのフォント (`nvim_set_hl()` の `font`、Neovim 0.13 以降) は、そのフォントで描く。フォントの大きさの指定は使わず、`:b` と `:i` は太字・斜体にする。隠す文字 (`conceal`) は描かない
- **リンク**: リンク先の付いた文字 (extmark の `url`) を Ctrl+クリックすると、既定のブラウザーで開く (`http` と `https` だけ)
- **終了コード**: `:cquit` の終了コードが、wingnvim の終了コードになる
- **カーソルの点滅とベル**: `guicursor` の `blinkwait`・`blinkon`・`blinkoff` に従って点滅する (窓が前面にあるあいだ)。ベルは Windows の音で鳴らし、`visualbell` なら画面を一瞬光らせる
- **マウスの横のボタン**: 戻る・進むボタンが `<X1Mouse>` `<X2Mouse>` として届くので、好きな操作を割り当てられる。`mousehide` に従い、文字を打っているあいだはポインターを隠す。`mousemoveevent` を入れると、マウスの動きが `<MouseMove>` として届く。`mousefocus` を入れると、マウスを乗せた分割がいまのウィンドウになる。タッチパッドの細かいスクロールは、ホイール 1 目盛りぶんたまるごとに送る
- **全画面表示**: F11 か `:WingnvimFullscreen` で切り替える。F11 にほかの割り当てがあれば、そちらが使われる
- **ファイルを選ぶダイアログ**: `:WingnvimOpen` で Windows の「開く」ダイアログからファイルを選んで開き、`:WingnvimSaveAs` で保存先を選んでその名前で保存する。gvim の `:browse e` と `:browse saveas` にあたる (nvim には `:browse` のダイアログがない)。最初に出るのはいまのファイルのフォルダで、`:WingnvimOpen ~\Documents` のようにフォルダも指定できる。割り当ての例: `nnoremap <M-e> <Cmd>WingnvimOpen<CR>`
- **印刷**: `:Hardcopy` (または `:WingnvimPrint`) で Windows の印刷ダイアログを出して、いまのバッファを刷る。nvim からなくなった `:hardcopy` の代わり。`:'<,'>Hardcopy` や `:10,50Hardcopy` のように範囲を付ければ、その行だけを刷る。ハイライトの色 (treesitter か `syntax`) と太字・斜体が付き、明るい色は白い紙で読めるように暗くする。長い行は折り返し、`number` がオンなら行番号を付け、ページごとにファイル名とページ番号を入れる。文字は画面のフォントの 10pt で、`let g:wingnvim_print_font = 'Consolas:h9'` で変えられる。PDF にしたいときは、プリンターに「Microsoft Print to PDF」を選ぶ
- **窓の濃さ**: 設定の `[window] opacity` を 100 より小さくすると、後ろの窓やデスクトップが透けて見える
- **タスクバーの進み具合**: 進み具合の知らせ (Neovim 0.13 以降) を、タスクバーのボタンに出す
- **Windows の終了**: 保存していない変更があるときは、Windows の終了やサインアウトを止めて、保存するかを尋ねる
- `guifont` の尊重 (カンマ区切りで候補を書ける。無いフォントは飛ばす)、ウィンドウ位置とサイズの記憶
- F13〜F24、テンキー、英数・無変換・変換などの名前のないキーも nvim に届く (下記)
- **キー入力は gvim と同じ考え方**: Ctrl+記号はキーボード配列が出す文字に従う (日本語配列の Ctrl+6 は `<C-6>`、Ctrl+Shift+6 は `<C-^>`)。US キーボードを日本語配列の設定のまま使うときは、設定ファイルで US 配列として読める
- **WSL のファイル** (`\\wsl.localhost\...`): 保存で実行権限を落とさない・新しいファイルは LF・シンボリックリンクをたどって開く
- **設定ファイル** `wingnvim.ini`: フォント・行間・起動時の大きさ・トレイ待機などを nvim より先に決められる (下記)

nvim に頼む拡張 UI は ext_linegrid・ext_tabline・ext_popupmenu (補完メニュー。設定で切れる) だけなので、nvim 側の表示は端末とほぼ同じです。プラグインの相性問題がほとんど起きません。

## インストール

[Releases](https://github.com/oskbt/wingnvim/releases) から。

- `wingnvim-<version>-setup.exe`: インストーラー。スタートメニューとアンインストーラー付き。「プログラムから開く」に登録される
- `wingnvim-<version>-windows-x64.zip`: exe だけ。好きな場所に置いて使う

インストーラーと exe はコード署名をしていないので、ダウンロードして実行すると Microsoft Defender SmartScreen が「Windows によって PC が保護されました」と表示して止めることがあります。その画面の「詳細情報」を押すと出る「実行」で起動できます。
zip の exe は、展開する前に zip を右クリック →「プロパティ」→「許可する」にチェックを入れておくと警告が出ません (PowerShell なら `Unblock-File .\wingnvim-<version>-windows-x64.zip`)。

### Neovim が必要です

wingnvim に Neovim 本体は入っていません。先に [Neovim](https://github.com/neovim/neovim) 0.10 以降を、次のどちらかで入れてください。

- winget で入れる: `winget install Neovim.Neovim`
- [Neovim のリリース](https://github.com/neovim/neovim/releases/latest) から Windows 用インストーラー (`nvim-win64.msi`) を入れる

詳しくは [Neovim のインストール手順](https://github.com/neovim/neovim/blob/master/INSTALL.md) にあります。

`nvim.exe` は PATH、または環境変数 `NVIMGUI_NVIM` のフルパス、または `C:\Program Files\Neovim\bin\nvim.exe` の順に探します。

既定フォントは Myrica M 12pt で、無ければ Consolas → Courier New → MS Gothic に落ちます。設定ファイルか、`:set guifont=HackGen:h11` のように変えられます。

フォントにない文字は、Windows が選ぶ代わりのフォントで描きます。Windows が見つけられない文字も、入っているフォントのどれかにあれば、そのフォントで描きます。私用領域 (U+E000〜U+F8FF など。フォントごとに好きな絵を割り当てる番号で、Nerd Fonts のアイコンなどが使う) の文字は別のフォントでは意味が変わるので、探さずに `guifont` と `guifontwide` のフォントにあるものだけを描きます。

どのフォントにもない文字は □ になります。その文字を持つフォントを入れれば、設定なしで表示されます。たとえばエジプトのヒエログリフの追加分 (U+13460〜U+143FA) は、[UniHieroglyphica](https://github.com/thesaurus-linguae-aegyptiae/unihieroglyphica) (SIL Open Font License) を入れると表示されます。

国旗の絵文字 (🇯🇵 など) は、Windows の絵文字フォントに絵がないので、英字 2 文字になります。国旗の絵を持つ色つきの絵文字フォント ([Twemoji Mozilla](https://github.com/mozilla/twemoji-colr/releases) など。コードは Apache License 2.0、絵は CC BY 4.0) を入れると、国旗と地域の旗 (🏴󠁧󠁢󠁥󠁮󠁧󠁿 など) をそのフォントで描きます。設定は要りません。フォントを入れたあとは、wingnvim を起動し直してください (タスクトレイで待機しているときは、いったん終了します)。

## 使い方

```
wingnvim.exe [nvim の引数...] [ファイル...]
```

| オプション | 意味 |
|---|---|
| `--new-window` | 既存のウィンドウに渡さず、必ず新しいウィンドウで開く |
| `--pos=x,y` | ウィンドウの位置 |
| `NVIMGUI_LOG=<path>` (環境変数) | デバッグログを追記する |

### SSH で別のマシンを編集する

Neovim 0.13 は `:connect ssh://host` で、SSH 越しに別のマシンの nvim へ繋げます。ただし Windows 付属の OpenSSH では動きません。
[wsl-ssh.nvim](https://github.com/oskbt/wsl-ssh.nvim) を入れると、Windows の Neovim が WSL の ssh を使うようになり、wingnvim の窓からそのまま繋げます (WSL に Neovim を入れる必要はありません)。

```vim
Plug 'oskbt/wsl-ssh.nvim'
```

```vim
:connect ssh://myhost
```

鍵や `~/.ssh/config` は WSL のものを使います。必要なものと設定は wsl-ssh.nvim の README にあります。
繋いだ窓を閉じても切断するだけで、リモートの nvim は動き続けます。

nvim 側では `g:nvimgui` が 1 になっているので、GUI のときだけの設定を書けます。
例: `if exists('g:nvimgui') | let g:scrollview_disabled = 1 | endif` (nvim-scrollview はこちらのバーと重複するので切る)。

## 設定ファイル (wingnvim.ini)

GUI 自身の設定で、nvim より先に読むので起動時から効きます。既定値を書いたものが同梱されています。

- zip 版: exe と同じフォルダの `wingnvim.ini`
- インストーラー版: `%USERPROFILE%\wingnvim.ini` (例: `C:\Users\you\wingnvim.ini`)。既にあれば上書きせず、アンインストールでも消しません

スタートメニューの「wingnvim の設定」、トレイアイコンの右クリック →「設定ファイルを開く」、または `wingnvim.exe --config` でメモ帳で開きます (なければ既定値で作ります)。書いていない項目は既定値です。

```ini
[font]
name = Myrica M        ; カンマ区切りで候補を並べられる (最初に見つかったもの)
size = 12
wide = BIZ UDゴシック   ; 全角文字のフォント (guifontwide)
linespace = 0          ; 行の間に足す px
ligatures = true       ; フォントの合字 (=> != など) を描く。false で 1 文字ずつの形

[window]
columns = 120          ; 起動時の大きさ (文字数)。書かなければ前回閉じたときの大きさ
lines = 40
opacity = 100          ; 窓の濃さ (20〜100 %)。100 より小さいと、後ろが透けて見える

[tray]
enabled = true         ; タスクトレイに待機して起動を速くする (既定 false)
autostart = true       ; Windows のサインイン時にトレイ待機を始める

[keyboard]
layout = us            ; auto (既定: Windows の配列に従う) / us
windows_shortcuts = true ; Ctrl+C / Ctrl+V などを Windows の意味にする (既定は false)

[ime]
off_in_normal = true   ; 挿入モードなどからノーマルモードに戻ったら IME を切る (既定 true)

[popupmenu]
native = true          ; 補完メニューを角丸のポップアップで描く。false なら nvim が文字のマス目に描く

[wsl]
fix = true             ; WSL のファイルの補正 (既定 true)

[gvimrc]
file = ~\.vim\_gnvimrc ; GUI 用の設定ファイル (既定なし)
```

- フォント・行間は nvim のオプションにも入るので、`_vimrc` の `set guifont=` / `guifontwide=` / `linespace=` があればそちらが勝ちます
- 書き間違いは、ウィンドウが表示されたときにダイアログで知らせます (その行は無視)
- `layout = us`: Windows の設定が日本語配列のままでも、キーの位置を US 配列として読みます。IME で日本語入力中の記号は IME に従います。US キーボードしか使わないなら、Windows の設定でハードウェアキーボードを「英語キーボード (101/102 キー)」にするのが確実です (その場合は `auto` のままで US 配列になります)
- 設定画面: タスクトレイのメニューの「設定...」(または `wingnvim.exe --settings`) で、`wingnvim.ini` の項目を選べる値と説明つきで編集できます。変えた項目の行だけを書き換え、ほかの行やコメントは残します。
- 情報の表示: 設定画面の「情報」ページ、または Neovim の `:WingnvimInfo` で、読み込んだ設定ファイル・フォント・マッピングなどの一覧を新しいバッファに出します。不具合の報告に貼れます。
- `wide_glyphs` (`[font]`): 字形が全角幅なのに nvim が 1 桁と数える文字 (丸数字 ❹・矢印など。どの文字かはフォントで変わります) の扱いです。既定の `fit` は、後ろが空白ならそのまま、文字が続くなら 1 桁に縮めて描き、隣の文字と重ねません。`double` にすると、字形が 1.2 桁以上ある文字を nvim に 2 桁と教えます (`setcellwidths()`)。1 文字ずつでは 2 桁にできない絵文字の組み合わせ (`1️⃣` など) には、直後に行内の仮想テキストで空白を 1 つ足して場所を空けます。全角幅のまま描かれ、カーソルも 2 桁ぶん動きますが、`:term` の中のプログラムとは桁がずれます。`listchars` / `fillchars` に使っている文字と `keep_narrow = ↵` に書いた文字は 1 桁のままです
- `[gvimrc] file`: nvim は gvimrc を読まないので、ここに書いたファイルを nvim の設定 (`init.vim`) を読み終えたあとに読み込みます。`$MYGVIMRC` にも入ります。gvim の `_gvimrc` をそのまま指定しても、nvim にない設定 (`guioptions` など) の行は飛ばして続きを読みますが、窓の位置を保存するような gvim 専用の処理は外した複製を使うのが安全です
- `off_in_normal`: 挿入・置換・コマンドライン・ターミナルから、ノーマル・ビジュアルなどのモードに戻ったら IME をオフにします (gvim と同じ動き)。nvim の `'iminsert'` は Windows の IME を動かさないので、GUI 側で切ります

## 事前起動 (タスクトレイ待機)

プラグインが多いと nvim の起動に何秒もかかります。インストーラーの「タスクトレイに待機して起動を速くする」を選ぶか (既定で選択)、`[tray] enabled = true` にすると、タスクトレイに常駐して、nvim を起動済みの隠れたウィンドウを 1 つ用意しておきます。
普通に起動すると (ファイルのダブルクリックなども)、その待機ウィンドウにカレントディレクトリとファイルを渡して表示し、すぐ次の待機ウィンドウを用意します。

- `wingnvim.exe --tray` で手動でも始められます。トレイアイコンのダブルクリックで新しいウィンドウ
- `-d` などの nvim のオプション付きの起動は、起動時にしか効かないので待機ウィンドウを使わず普通に起動します
- 待機ウィンドウの nvim はホームディレクトリで起動します (表示するときに起動側のディレクトリへ `:cd` します)
- 設定ファイルを書き換えると、トレイが待機ウィンドウを新しい設定で作り直します。`enabled = false` にするとトレイは終わります
- nvim の設定 (`init.vim`・`_vimrc` など、待機ウィンドウの nvim が読み込んだスクリプトと、それと同じフォルダの `.vim` / `.lua`) を書き換えたときも、待機ウィンドウを作り直します。1 分以内に続けて起きたときは、次を作るのを 1 分待ちます
- `autostart = true` の自動開始は、タスクスケジューラの「ログオン時」のタスク (名前 `wingnvim`) で登録します。スタートアップ (Run キー) と違ってサインイン直後に始まります
- 待機ウィンドウが間に合わずに普通に起動したときは、nvim の読み込みが終わるまで窓の中央に「起動しています」と表示します

### 注意: 管理者権限

管理者として起動したウィンドウには、PowerToys Keyboard Manager などの通常権限のツールが作るキーは届きません (Windows の UIPI)。F13 などを PowerToys で作っている場合は、wingnvim を通常権限で起動するか、PowerToys を管理者として実行してください。

## 名前のないキーの割り当て

英数・カタカナひらがな・無変換・変換・半角/全角・アプリ・Pause・ScrollLock・ブラウザやメディアのキーは
nvim に名前がないので、`<Char-0xE000 + 仮想キーコード>` として送ります (Shift は +0x100、Ctrl は +0x200、Alt は +0x400)。
割り当てがあるときだけ効き、なければ何も起きません。F13〜F24 とテンキー (`<k0>`〜`<k9>`, `<kPlus>` など) はそのままの名前で送ります。

| キー | 仮想キー | 書き方 |
|---|---|---|
| 無変換 | 0x1D | `<Char-0xE01D>` |
| 変換 | 0x1C | `<Char-0xE01C>` |
| カタカナひらがな | 0xF2 | `<Char-0xE0F2>` |
| 英数 | 0xF0 | `<Char-0xE0F0>` |
| 半角/全角 | 0x19 | `<Char-0xE019>` |
| アプリ (メニュー) | 0x5D | `<Char-0xE05D>` |

例: `nnoremap <Char-0xE01D> :nohlsearch<CR>` (無変換で検索ハイライトを消す)、
`inoremap <Char-0xE01C> <Esc>` (変換でノーマルモードへ)。

## ビルド

Rust (stable) と Windows SDK があれば `cargo build --release` だけです。依存は `windows` クレートと msgpack 周りのみで、C++ のビルドツールは要りません。

```powershell
cargo build --release
.\target\release\wingnvim.exe
```

インストーラーは [Inno Setup](https://jrsoftware.org/isinfo.php) で `installer\wingnvim.iss` をコンパイルします。`installer\build-release.ps1` で exe・インストーラー・zip をまとめて `dist\` に作れます。バージョンは `Cargo.toml` の version だけで決まります。

リリースは GitHub Actions で作ります: `Cargo.toml` の version を上げて push し、タグ `v<version>` を push すると、ビルド・テストしてインストーラーと zip を下書きのリリースに添付します。リリースノートを書いてから Releases の画面で公開します。

テストは `cargo test --release` (nvim があれば `nvim --clean` で Lua 側も、WSL があれば WSL 上のファイルの読み書きも確かめます)。
実際にウィンドウを出す E2E テストは `cargo test --release -- --ignored --test-threads=1` です。

## 制限・未対応

- Windows 専用。他 OS に移す予定はありません
- 折り畳みや折り返しが多いバッファでは、つまみの位置が行番号ベースの近似になります
- US キーボードの <code>`</code> キーは、Windows が日本語配列の設定だと「半角/全角」として IME に取られます
- コマンドラインやメッセージを窓の部品として描く拡張 UI (ext_cmdline・ext_messages など) は使っていません
- Neovim 0.12 の `:connect!` は、元の nvim が繋ぎ先を窓に知らせる前に終わることがあり、そのときは窓が閉じます。0.12 では `!` なしの `:connect` を使ってください (元の nvim は動き続けます)
- `:connect` で繋ぎ替えるとき、元の nvim が終わるまでの 1 秒ほど、コンソールの窓が出ることがあります。自動で閉じます
- `:connect ssh://...` は、Windows 付属の OpenSSH では Neovim が対応していないので、そのままでは使えません。[wsl-ssh.nvim](https://github.com/oskbt/wsl-ssh.nvim) を入れると使えます。アドレスなしの `:connect` は Windows で動いている nvim を一覧に出さないので、アドレスを指定してください (相手の nvim で `:echo v:servername` とすると分かります)
- 別のマシンや WSL の nvim に繋いでいるあいだは、窓に落としたファイルは開けません (Windows のパスが相手側では通じないため)。`:WingnvimOpen` と `:WingnvimSaveAs` も使えません

## ライセンス

MIT
