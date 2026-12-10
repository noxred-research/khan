" Actual Vim harness; never substitutes a client or server.
set encoding=utf-8 hidden noswapfile modeline
let s:root = $KHAN_EDITOR_CASE
let &runtimepath = $KHAN_EDITOR_VIM . ',' . &runtimepath
runtime plugin/khan.vim
let g:lsp_auto_enable = 0
if $KHAN_EDITOR_CLIENT !=# ''
    let &runtimepath = $KHAN_EDITOR_CLIENT . ',' . &runtimepath
    runtime plugin/lsp.vim
endif
filetype plugin indent on
syntax enable
let g:khan_lsp_command = [$KHAN_EDITOR_BIN, 'lsp', '--stdio']
let g:khan_lsp_root_uri = 'file://' . s:root
let g:khan_lsp_profile = $KHAN_EDITOR_PROFILE
let s:diagnostics = []
let s:observed = []

let s:responses = []
let s:navigation_methods = ['textDocument/definition', 'textDocument/references', 'textDocument/hover',
            \ 'textDocument/rename', 'textDocument/prepareRename']

function! s:observe(server, data) abort
    let l:q = get(a:data, 'request', {})
    if has_key(l:q, 'method') && index(s:navigation_methods, l:q.method) >= 0
        call add(s:responses, {'method': l:q.method, 'params': get(l:q, 'params', v:null),
                    \ 'response': get(a:data, 'response', {})})
    endif
    let l:r = get(a:data, 'response', {})
    if get(l:r, 'method', '') ==# 'textDocument/publishDiagnostics'
        let s:diagnostics = get(get(l:r, 'params', {}), 'diagnostics', [])
        call add(s:observed, get(l:r.params, 'uri', ''))
    endif
endfunction

function! s:wait(expression) abort
    if !empty(v:errors) | throw join(v:errors, "\n") | endif
    let l:deadline = reltime()
    while !eval(a:expression) && reltimefloat(reltime(l:deadline)) < 10
        sleep 10m
    endwhile
    call assert_true(eval(a:expression), 'timeout: ' . a:expression)
    if !empty(v:errors) | throw join(v:errors, "\n") | endif
endfunction

function! s:count(method) abort
    return len(filter(copy(s:responses), 'v:val.method ==# a:method'))
endfunction

function! s:last(method) abort
    let l:hits = filter(copy(s:responses), 'v:val.method ==# a:method')
    return empty(l:hits) ? {} : l:hits[-1].response
endfunction

" Byte positions [line, column] (1-based) of every whole-word match in the buffer.
function! s:positions(word) abort
    let l:found = []
    for l:lnum in range(1, line('$'))
        let l:line = getline(l:lnum)
        let l:start = 0
        while 1
            let l:m = matchstrpos(l:line, '\<' . a:word . '\>', l:start)
            if l:m[1] < 0 | break | endif
            call add(l:found, [l:lnum, l:m[1] + 1])
            let l:start = l:m[2]
        endwhile
    endfor
    return l:found
endfunction

function! s:order(a, b) abort
    return a:a[0] == a:b[0] ? a:a[1] - a:b[1] : a:a[0] - a:b[0]
endfunction

" Real vim-lsp :LspDefinition / :LspReferences / :LspHover entry points.
function! s:request(method, position) abort
    let l:before = s:count(a:method)
    call cursor(a:position[0], a:position[1])
    call setqflist([], 'f')
    if a:method ==# 'textDocument/definition'
        call lsp#ui#vim#definition(0)
    elseif a:method ==# 'textDocument/references'
        call lsp#ui#vim#references({})
    else
        call lsp#internal#document_hover#under_cursor#do({})
    endif
    call s:wait('s:count("' . a:method . '") > ' . l:before)
    return s:last(a:method)
endfunction

function! s:navigation(checks) abort
    let l:buf = bufnr('%')
    let l:profile = $KHAN_EDITOR_PROFILE
    let l:capabilities = lsp#get_server_capabilities(b:khan_session.name)
    call assert_true(get(l:capabilities, 'definitionProvider', 0))
    call assert_true(get(l:capabilities, 'referencesProvider', 0))
    call assert_true(get(l:capabilities, 'hoverProvider', 0))
    call assert_false(has_key(l:capabilities, 'renameProvider'))
    call s:source(s:root . '/nav.kh')
    let l:text = join(getline(1, '$'), "\n")
    " (word, number of matches, index of the use that carries the cursor)
    let l:targets = [['x', 3, 2], ['twice', 2, 1], ['y', 2, 1]]
    if l:profile ==# 'annotated-generics-experiment-0'
        let l:targets += [['id', 2, 1], ['T', 4, 2]]
    endif
    for [l:word, l:count, l:index] in l:targets
        let l:expected = s:positions(l:word)
        call assert_equal(l:count, len(l:expected), l:word)
        " Definition: the editor cursor lands on the first match (the binding).
        let l:response = s:request('textDocument/definition', l:expected[l:index])
        call assert_equal(v:t_dict, type(get(l:response, 'result', 0)), l:word . ' definition result')
        call s:wait('getpos(".")[1:2] ==# ' . string(l:expected[0]))
        call add(a:checks, {'editor': 'vim', 'method': 'textDocument/definition', 'word': l:word,
                    \ 'from': l:expected[l:index], 'landed': getpos('.')[1:2]})
        " References include the declaration (vim-lsp sends includeDeclaration true).
        let l:response = s:request('textDocument/references', l:expected[l:index])
        call assert_true(l:response.result[0].uri =~# '/input.kh$')
        call s:wait('len(getqflist()) == ' . l:count)
        let l:got = sort(map(getqflist(), '[v:val.lnum, v:val.col]'), function('s:order'))
        call assert_equal(sort(copy(l:expected), function('s:order')), l:got, l:word . ' references')
        call assert_equal([l:buf], uniq(map(getqflist(), 'v:val.bufnr')))
        call add(a:checks, {'editor': 'vim', 'method': 'textDocument/references', 'word': l:word,
                    \ 'from': l:expected[l:index], 'locations': l:got})
        cclose
        execute 'buffer ' . l:buf
    endfor
    let l:x = s:positions('x')
    let l:response = s:request('textDocument/hover', l:x[2])
    call assert_match('i64', l:response.result.contents.value)
    call add(a:checks, {'editor': 'vim', 'method': 'textDocument/hover', 'word': 'x',
                \ 'from': l:x[2], 'contents': l:response.result.contents.value})
    " Rename is not advertised; the real vim-lsp rename entry point sends nothing and edits nothing.
    try
        silent! call lsp#ui#vim#rename({})
    catch
    endtry
    sleep 100m
    call assert_equal(0, s:count('textDocument/rename') + s:count('textDocument/prepareRename'))
    call assert_equal(l:text, join(getline(1, '$'), "\n"))
    call add(a:checks, {'editor': 'vim', 'method': 'textDocument/rename', 'refused': v:true,
                \ 'requests_sent': 0, 'buffer_unchanged': v:true})
    " Invalid source returns no stale semantic result from either request.
    call s:source(s:root . '/invalid.kh')
    for l:method in ['textDocument/definition', 'textDocument/references']
        let l:response = s:request(l:method, [1, 5])
        call assert_equal(v:null, l:response.result, l:method . ' on invalid source')
        call assert_equal([], getqflist())
        call add(a:checks, {'editor': 'vim', 'method': l:method, 'invalid_source_result': v:null})
    endfor
    call assert_equal(1, s:count('textDocument/hover'))
endfunction

function! s:source(path) abort
    let l:lines = readfile(a:path, 'b')
    let l:eol = len(l:lines) > 1 && l:lines[-1] ==# ''
    if l:eol | call remove(l:lines, -1) | endif
    call setline(1, l:lines)
    if line('$') > len(l:lines) | call deletebufline('%', len(l:lines) + 1, '$') | endif
    let &l:endofline = l:eol
    setlocal nofixendofline
endfunction

try
    execute 'edit ' . fnameescape(s:root . '/input.kh')
    call assert_equal('khan', &filetype)
    call assert_equal(4, &shiftwidth)
    call assert_false(&modeline)
    call assert_false(exists('b:khan_session'))
    if $KHAN_EDITOR_CLIENT ==# ''
        call assert_equal(0, khan#start())
        call assert_match('vim-lsp unavailable', b:khan_last_error)
        call assert_equal(0, khan#format())
        call assert_false(filereadable(s:root . '/executed'))
    else
        execute 'edit ' . fnameescape(s:root . '/other.kh')
        let s:other = bufnr('%')
        execute 'buffer ' . bufnr(s:root . '/input.kh')
        call assert_equal([], lsp#get_allowed_servers())
        execute 'edit ' . fnameescape(s:root . '/bad name.kh')
        call assert_equal(0, khan#start())
        call assert_match('buffer URI', b:khan_last_error)
        execute 'buffer ' . bufnr(s:root . '/input.kh')
        let s:valid_root = g:khan_lsp_root_uri
        let g:khan_lsp_root_uri = s:valid_root . '/bad%20root'
        call assert_equal(0, khan#start())
        let g:khan_lsp_root_uri = s:valid_root
        call assert_equal(1, khan#start())
        call lsp#register_notifications('test-observer', function('s:observe'))
        call s:wait("get(b:, 'khan_document_version', 0) >= 1")
        call assert_equal([], s:diagnostics)
        call assert_equal([], lsp#get_allowed_servers(s:other))
        call assert_equal(0, khan#start())
        let s:session = deepcopy(b:khan_session)
        let g:khan_lsp_profile = 'not-a-profile'
        call assert_equal(s:session.profile, b:khan_session.profile)
        let g:khan_lsp_profile = $KHAN_EDITOR_PROFILE
        call s:source(s:root . '/unsaved.kh')
        let s:original = join(lsp#utils#buffer#_get_lines(bufnr('%')), "\n")
        call cursor(2, 4)
        let s:position = getpos('.')
        call assert_equal(1, khan#format())
        call s:wait("b:khan_format_status !=# 'pending'")
        call assert_equal('applied', b:khan_format_status)
        call assert_notequal(s:original, join(lsp#utils#buffer#_get_lines(bufnr('%')), "\n"))
        call assert_equal(s:position[1:2], getpos('.')[1:2])
        let s:formatted = join(lsp#utils#buffer#_get_lines(bufnr('%')), "\n")
        call assert_match('# tail 😀', s:formatted)
        call assert_match('\\u{301}', s:formatted)
        call writefile(split(s:formatted, "\n", 1), s:root . '/vim-formatted.kh', 'b')
        call assert_equal(1, khan#format())
        call s:wait("b:khan_format_status !=# 'pending'")
        call assert_equal('unchanged', b:khan_format_status)
        call assert_equal(s:formatted, join(lsp#utils#buffer#_get_lines(bufnr('%')), "\n"))
        undo
        call assert_equal(s:original, join(lsp#utils#buffer#_get_lines(bufnr('%')), "\n"))
        " Real request, then typing before Vim dispatches its response.
        call assert_equal(1, khan#format())
        call append(line('$'), '# user typing must survive')
        let s:typed = join(lsp#utils#buffer#_get_lines(bufnr('%')), "\n")
        call s:wait("b:khan_last_error =~# 'stale'")
        call assert_equal(s:typed, join(lsp#utils#buffer#_get_lines(bufnr('%')), "\n"))
        let s:input = bufnr('%')
        call assert_equal(1, khan#format())
        execute 'buffer ' . s:other
        call s:wait("getbufvar(s:input, 'khan_format_status') ==# 'rejected'")
        execute 'buffer ' . s:input
        call assert_equal(s:typed, join(lsp#utils#buffer#_get_lines(bufnr('%')), "\n"))
        call s:source(s:root . '/invalid.kh')
        let s:invalid = join(lsp#utils#buffer#_get_lines(bufnr('%')), "\n")
        let b:khan_last_error = ''
        call assert_equal(1, khan#format())
        call s:wait("b:khan_last_error =~# 'formatting failed'")
        call assert_equal(s:invalid, join(lsp#utils#buffer#_get_lines(bufnr('%')), "\n"))
        call assert_true(!empty(filter(copy(s:diagnostics), 'get(v:val, "code", "") ==# "E0205"')), 'actual type diagnostic E0205 missing')
        call s:source(s:root . '/unsupported-literal.kh')
        let b:khan_last_error = ''
        call assert_equal(1, khan#format())
        call s:wait("b:khan_last_error =~# 'formatting failed'")
        call assert_true(!empty(filter(copy(s:diagnostics), 'get(v:val, "code", "") ==# "TX001"')), 'unsupported string profile did not report TX001')
        call assert_equal(['file://' . s:root . '/input.kh'], uniq(sort(copy(s:observed))))
        let s:checks = []
        call s:navigation(s:checks)
        call writefile([json_encode({'status': empty(v:errors) ? 'pass' : 'fail', 'editor': 'vim',
                    \ 'vim_version': v:versionlong, 'profile': $KHAN_EDITOR_PROFILE, 'checks': s:checks})],
                    \ s:root . '/navigation.json')
        call s:source(s:root . '/unsaved.kh')
        call assert_equal(1, khan#format())
        let s:before_stop = join(lsp#utils#buffer#_get_lines(bufnr('%')), "\n")
        call khan#stop()
        sleep 200m
        call assert_equal(s:before_stop, join(lsp#utils#buffer#_get_lines(bufnr('%')), "\n"))
        call assert_equal('khan', &filetype)
        call assert_equal([], lsp#get_allowed_servers())
        call assert_false(filereadable(s:root . '/executed'))
        " A real outstanding request cannot edit another buffer after close.
        call assert_equal(1, khan#start())
        call s:wait("get(b:, 'khan_document_version', 0) >= 1")
        call assert_equal(1, khan#format())
        let s:other_text = getbufline(s:other, 1, '$')
        execute 'bwipeout! ' . bufnr('%')
        execute 'buffer ' . s:other
        sleep 200m
        call assert_equal(s:other_text, getline(1, '$'))
    endif
    if !empty(v:errors) | throw join(v:errors, "\n") | endif
    call writefile(['PASS actual Vim ' . v:versionlong . ' profile=' . $KHAN_EDITOR_PROFILE . ' client=' . $KHAN_EDITOR_CLIENT], s:root . '/vim-result.txt')
    qall!
catch
    call writefile(split(execute('messages'), "\n"), s:root . '/vim-messages.txt')
    if $KHAN_EDITOR_CLIENT !=# ''
        call writefile([lsp#get_server_status()], s:root . '/vim-server-status.txt')
    endif
    call writefile([v:exception, v:throwpoint] + v:errors, s:root . '/vim-result.txt')
    cquit
endtry
