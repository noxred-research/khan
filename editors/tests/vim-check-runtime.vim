" Actual Vim harness for the explicit saved-file `:KhanCheck` fallback. No LSP client.
" Expected positions come from the buffer text (searchpos), never from the compiler.
set encoding=utf-8 hidden noswapfile modeline
let s:case = $KHAN_EDITOR_CASE
let &runtimepath = $KHAN_EDITOR_VIM . ',' . &runtimepath
runtime plugin/khan.vim
filetype plugin indent on
syntax enable
let g:khan_check_command = [$KHAN_EDITOR_BIN]
let g:khan_check_profile = $KHAN_EDITOR_PROFILE
let s:checks = []

function! s:record(name, passed, detail) abort
    call add(s:checks, {'name': a:name, 'pass': a:passed ? v:true : v:false, 'detail': a:detail})
    if !a:passed
        call writefile([json_encode({'status': 'fail', 'checks': s:checks})], s:case . '/check.json')
        cquit 1
    endif
endfunction

function! s:open(file) abort
    execute 'edit ' . fnameescape(s:case . '/' . a:file)
    call s:record('open ' . a:file . ' is khan', &filetype ==# 'khan', &filetype)
endfunction

function! s:sentinel() abort
    call setqflist([], ' ', {'title': 'sentinel', 'items': [{'filename': s:case . '/clean.kh', 'lnum': 1, 'text': 'sentinel'}]})
endfunction

function! s:refused(name, fragment) abort
    call s:sentinel()
    let b:khan_check_status = ''
    KhanCheck
    call s:record(a:name . ': refused', get(b:, 'khan_check_status', '') ==# 'refused', get(b:, 'khan_check_status', ''))
    call s:record(a:name . ': message', get(b:, 'khan_last_error', '') =~# a:fragment, get(b:, 'khan_last_error', ''))
    call s:record(a:name . ': quickfix untouched', getqflist({'title': 1}).title ==# 'sentinel', getqflist({'title': 1}).title)
endfunction

" Real file on disk is the snapshot: record disk bytes before and after.
let s:disk = {}
for s:name in ['clean.kh', 'bad.kh', 'bad-unicode.kh', 'bad-crlf.kh']
    let s:disk[s:name] = readblob(s:case . '/' . s:name)
endfor

" 1. Valid source: no diagnostics, and the quickfix list says it is a saved snapshot.
call s:open('clean.kh')
call s:sentinel()
KhanCheck
call s:record('clean: status', b:khan_check_status ==# 'clean', b:khan_check_status)
call s:record('clean: no items', len(getqflist()) == 0, string(getqflist()))
call s:record('clean: snapshot title', getqflist({'title': 1}).title =~# 'saved file ' . s:case . '/clean.kh', getqflist({'title': 1}).title)

" 2. Invalid source, plain ASCII, then a Unicode prefix, then CRLF: the error is at '+'.
for s:file in ['bad.kh', 'bad-unicode.kh', 'bad-crlf.kh']
    call s:open(s:file)
    call cursor(1, 1)
    let s:expected = searchpos('+', 'W')
    call s:record(s:file . ': fixture has +', s:expected[0] > 0, string(s:expected))
    call s:sentinel()
    KhanCheck
    let s:items = getqflist()
    call s:record(s:file . ': status', b:khan_check_status ==# 'diagnostics', b:khan_check_status)
    call s:record(s:file . ': one item', len(s:items) == 1, string(s:items))
    call s:record(s:file . ': position', [s:items[0].lnum, s:items[0].col] == s:expected, string([s:items[0].lnum, s:items[0].col]) . ' != ' . string(s:expected))
    call s:record(s:file . ': code and types', s:items[0].text =~# '^E\d\{4}: ' && s:items[0].text =~# 'i64' && s:items[0].text =~# 'bool', s:items[0].text)
    call s:record(s:file . ': bound to buffer', s:items[0].bufnr == bufnr('%'), string(s:items[0].bufnr))
    call s:record(s:file . ': snapshot recorded', b:khan_check_snapshot ==# s:case . '/' . s:file, b:khan_check_snapshot)
    call s:record(s:file . ': no stale quickfix', getqflist({'title': 1}).title =~# 'khan check, saved file', getqflist({'title': 1}).title)
endfor
let s:position_receipt = [s:expected[0], s:expected[1]]

" 3. Unsaved changes are never checked as if current.
call s:open('bad.kh')
execute "normal! Ox\<Esc>"
call s:refused('modified buffer', 'unsaved changes')
setlocal nomodified

" 4. Refusals before any process starts: configuration is explicit and absolute.
let s:good_command = g:khan_check_command
let s:good_profile = g:khan_check_profile
call s:open('bad.kh')
let g:khan_check_command = ['khan']
call s:refused('relative executable', 'trusted absolute executable')
let g:khan_check_command = [s:case . '/not-installed']
call s:refused('missing executable', 'trusted absolute executable')
let g:khan_check_command = []
call s:refused('empty command', 'trusted absolute executable')
let g:khan_check_command = [s:case . '/stub-marker']
let g:khan_check_profile = 'data-types-experiment-0'
call s:refused('unsupported profile', 'supported g:khan_check_profile')
let g:khan_check_profile = ''
call s:refused('missing profile', 'supported g:khan_check_profile')
call s:record('refusals started no process', !filereadable(s:case . '/marker-ran'), 'marker present')

" 5. A compiler that fails or lies is a visible refusal, never an empty success.
let g:khan_check_profile = s:good_profile
for s:stub in [['stub-exit3', 'exit 3'], ['stub-garbage', 'no diagnostic report'], ['stub-wrongkind', 'no diagnostic report'],
            \ ['stub-clean-with-diagnostics', 'no diagnostic report'], ['stub-empty-with-exit1', 'no diagnostic report'],
            \ ['stub-wrong-encoding', 'no diagnostic report']]
    let g:khan_check_command = [s:case . '/' . s:stub[0]]
    call s:refused(s:stub[0], s:stub[1])
endfor
let g:khan_check_command = [s:case . '/stub-huge']
call s:refused('stub-huge', 'budget')
let g:khan_check_timeout_ms = 400
let g:khan_check_command = [s:case . '/stub-hang']
call s:refused('stub-hang', 'budget')
unlet g:khan_check_timeout_ms
let g:khan_check_command = s:good_command

" 5b. The vim-lsp grant is the single diagnostic owner: refuse while it is active,
" work again after revocation. Needs the reviewed vim-lsp client (optional).
if $KHAN_EDITOR_CLIENT !=# ''
    let &runtimepath = $KHAN_EDITOR_CLIENT . ',' . &runtimepath
    let g:lsp_auto_enable = 0
    runtime plugin/lsp.vim
    let g:khan_lsp_command = [$KHAN_EDITOR_BIN, 'lsp', '--stdio']
    let g:khan_lsp_root_uri = 'file://' . s:case
    let g:khan_lsp_profile = $KHAN_EDITOR_PROFILE
    call s:open('clean.kh')
    KhanLspStart
    call s:refused('LSP owner active', 'diagnostic owner')
    KhanLspStop
    call s:open('clean.kh')
    call s:sentinel()
    KhanCheck
    call s:record('after LSP stop: check works again', b:khan_check_status ==# 'clean', b:khan_check_status)
endif
" 6. The command is buffer-local to Khan buffers and starts nothing by itself.
enew
call s:record('KhanCheck absent outside khan buffers', exists(':KhanCheck') != 2, string(exists(':KhanCheck')))
call s:record('no autocmd runs the check', empty(filter(split(execute('autocmd'), "\n"), 'v:val =~# "khan_check"')), 'autocmd present')

for s:name in keys(s:disk)
    call s:record('disk unchanged ' . s:name, readblob(s:case . '/' . s:name) == s:disk[s:name], s:name)
endfor
call writefile([json_encode({'status': 'pass', 'checks': s:checks, 'position': s:position_receipt})], s:case . '/check.json')
qa!
