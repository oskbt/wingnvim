" wingnvim: Windows のショートカット
"
" wingnvim.ini の [keyboard] windows_shortcuts = true のとき、wingnvim が Neovim の設定
" (init.vim / init.lua) より先に、このファイルを読み込みます。Vim の mswin.vim が手本です。
"
" - このファイルは自由に書き換えられます。消すと、次に開くときに元の内容で作り直します。
" - 設定より先に読むので、init.vim (_vimrc) に同じキーの割り当てを書けば、そちらが勝ちます。
" - 変更は、新しく開くウィンドウから効きます。

" Shift+矢印で選択し、選択中に文字を打つと置き換わる (mswin.vim の behave mswin と同じ)
set selectmode=mouse,key
set keymodel=startsel,stopsel
set selection=exclusive
" 行頭・行末で ← → を押すと、前後の行へ移る
set whichwrap+=<,>,[,]

" 選択中の BackSpace は削除
vnoremap <BS> d

" Ctrl+X / Shift+Del: 切り取り
vnoremap <C-X> "+x
vnoremap <S-Del> "+x

" Ctrl+C / Ctrl+Insert: コピー
vnoremap <C-C> "+y
vnoremap <C-Insert> "+y

" Ctrl+V / Shift+Insert: 貼り付け
nnoremap <C-V> "+gP
nnoremap <S-Insert> "+gP
" コマンドラインでは、貼り付けた中身をキー入力として解釈させず、そのまま入れる
cnoremap <C-V> <C-R><C-R>+
cnoremap <S-Insert> <C-R><C-R>+
" 挿入中・選択中 (選択中は置き換え)。Neovim 付属の autoload/paste.vim を使う
exe 'inoremap <script> <C-V> <C-G>u' . paste#paste_cmd['i']
exe 'vnoremap <script> <C-V> ' . paste#paste_cmd['v']
imap <S-Insert> <C-V>
vmap <S-Insert> <C-V>
" :terminal の中
tnoremap <C-V> <C-\><C-N>"+pi
tnoremap <S-Insert> <C-\><C-N>"+pi

" Ctrl+V を貼り付けに使うので、矩形選択は Ctrl+Q
nnoremap <C-Q> <C-V>
xnoremap <C-Q> <C-V>

" Ctrl+S: 保存
nnoremap <C-S> <Cmd>update<CR>
inoremap <C-S> <Cmd>update<CR>
vnoremap <C-S> <Esc><Cmd>update<CR>

" Ctrl+Z: 元に戻す / Ctrl+Y: やり直し
nnoremap <C-Z> u
inoremap <C-Z> <C-O>u
vnoremap <C-Z> <Esc>u
nnoremap <C-Y> <C-R>
inoremap <C-Y> <C-O><C-R>
vnoremap <C-Y> <Esc><C-R>

" Ctrl+A: すべて選択
nnoremap <C-A> gggH<C-O>G
inoremap <C-A> <C-O>gg<C-O>gH<C-O>G
cnoremap <C-A> <C-C>gggH<C-O>G
onoremap <C-A> <C-C>gggH<C-O>G
snoremap <C-A> <C-C>gggH<C-O>G
xnoremap <C-A> <C-C>ggVG

" Ctrl+Tab / Ctrl+Shift+Tab: 次のタブ / 前のタブ
nnoremap <C-Tab> <Cmd>tabnext<CR>
inoremap <C-Tab> <Cmd>tabnext<CR>
vnoremap <C-Tab> <Cmd>tabnext<CR>
tnoremap <C-Tab> <Cmd>tabnext<CR>
nnoremap <C-S-Tab> <Cmd>tabprevious<CR>
inoremap <C-S-Tab> <Cmd>tabprevious<CR>
vnoremap <C-S-Tab> <Cmd>tabprevious<CR>
tnoremap <C-S-Tab> <Cmd>tabprevious<CR>

" Ctrl+F4: ウィンドウを閉じる (最後の 1 つは閉じない)
nnoremap <C-F4> <Cmd>silent! close<CR>
inoremap <C-F4> <Cmd>silent! close<CR>
vnoremap <C-F4> <Cmd>silent! close<CR>
