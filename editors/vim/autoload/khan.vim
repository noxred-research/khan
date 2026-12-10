" Thin vim-lsp adapter. Reviewed against faded7c4f3715556864db4d52c95696eaa88d07f.
let s:generation = 0
let s:sessions = {}
let s:pending = {}
let s:versions = {}
let s:connections = {}
let s:profiles = ['legacy', 'row-effects-experiment-0', 'annotated-generics-experiment-0']

function! khan#setup() abort
    augroup khan_filetype
        autocmd!
        " Deny modelines before reading, not only after selecting the ftplugin.
        autocmd BufReadPre *.kh setlocal nomodeline noswapfile noundofile
        autocmd BufRead,BufNewFile *.kh call khan#filetype()
    augroup END
endfunction

function! khan#filetype() abort
    " A .kh extension is the trusted registration. Content-based FALLBACK conf
    " detection must not outrank it, even if :filetype ran before our plugin.
    if !has_key(s:sessions, bufnr('%'))
        setlocal filetype=khan
    endif
    setlocal nomodeline noswapfile noundofile
endfunction

function! s:fail(message) abort
    let b:khan_last_error = a:message
    echohl ErrorMsg | echom 'Khan: ' . a:message | echohl None
    return 0
endfunction

function! s:format_fail(snapshot, message) abort
    if bufexists(a:snapshot.buf)
        call setbufvar(a:snapshot.buf, 'khan_last_error', a:message)
        call setbufvar(a:snapshot.buf, 'khan_format_status', 'rejected')
    endif
    echohl ErrorMsg | echom 'Khan: ' . a:message | echohl None
endfunction

function! s:uri_valid(uri) abort
    if type(a:uri) != v:t_string || a:uri !~# '^file:///[!-~]\+$'
        return 0
    endif
    let l:path = strpart(a:uri, 7)
    return l:path !~# '[%\\?#]' && l:path !~# '//' && l:path !~# '/\.\.?\%(/\|$\)' && l:path !~# '/$'
endfunction

function! s:command(session, info) abort
    " A revoked/closed grant cannot be restarted by a generic vim-lsp action.
    return get(s:sessions, a:session.buf, {}) ==# a:session && bufexists(a:session.buf)
                \ && getbufvar(a:session.buf, '&filetype') ==# a:session.filetype ? copy(a:session.argv) : []
endfunction

function! khan#start() abort
    if !has('channel') || !has('job') || !has('patch-9.2.0') || &encoding !=# 'utf-8'
        return s:fail('requires actual Vim 9.2 with +channel, +job and encoding=utf-8')
    endif
    if empty(globpath(&runtimepath, 'autoload/lsp.vim'))
        return s:fail('vim-lsp unavailable; install the reviewed client separately (no fallback client)')
    endif
    let l:buf = bufnr('%')
    if has_key(s:sessions, l:buf)
        return s:fail('session already active; KhanLspStop before changing profile/root/executable')
    endif
    let l:argv = deepcopy(get(g:, 'khan_lsp_command', []))
    let l:root = get(g:, 'khan_lsp_root_uri', '')
    let l:profile = get(g:, 'khan_lsp_profile', '')
    if type(l:argv) != v:t_list || empty(l:argv) || len(filter(copy(l:argv), 'type(v:val) != v:t_string'))
                \ || l:argv[0] !~# '^/' || !executable(l:argv[0])
        return s:fail('set g:khan_lsp_command to a trusted absolute executable plus argument list')
    endif
    if index(s:profiles, l:profile) < 0 || !s:uri_valid(l:root)
        return s:fail('set an explicit supported g:khan_lsp_profile and normalized g:khan_lsp_root_uri')
    endif
    let l:uri = lsp#utils#get_buffer_uri(l:buf)
    if !s:uri_valid(l:uri) || stridx(l:uri, l:root . '/') != 0
        return s:fail('buffer URI outside explicit root grant, or unsupported escaped/non-ASCII URI')
    endif
    if !empty(lsp#get_allowed_servers(l:buf)) || get(b:, 'ale_enabled', get(g:, 'ale_enabled', 0))
        return s:fail('another LSP/lint owner is enabled; disable it before KhanLspStart')
    endif
    let s:generation += 1
    let l:session = {'buf': l:buf, 'name': 'khan-' . s:generation,
                \ 'filetype': 'khan.lsp' . s:generation, 'uri': l:uri, 'root': l:root,
                \ 'profile': l:profile, 'argv': l:argv, 'generation': s:generation}
    let s:sessions[l:buf] = l:session
    let s:versions[l:session.name] = 0
    let s:connections[l:session.name] = 0
    call lsp#register_server({'name': l:session.name, 'allowlist': [l:session.filetype],
                \ 'cmd': function('s:command', [l:session]),
                \ 'root_uri': {info -> l:session.root}, 'languageId': {info -> 'khan'},
                \ 'initialization_options': {'khan': {'languageProfile': l:session.profile}}})
    call lsp#register_notifications(l:session.name, function('s:observe', [l:session]))
    let b:khan_session = deepcopy(l:session)
    let b:khan_document_version = 0
    let b:khan_last_error = ''
    let &l:filetype = l:session.filetype
    setlocal syntax=khan nomodeline
    augroup khan_grant_lifecycle
        execute 'autocmd! BufWipeout,BufDelete,BufFilePre <buffer=' . l:buf . '>'
        execute 'autocmd BufWipeout,BufDelete,BufFilePre <buffer=' . l:buf . '> call khan#revoke(' . l:buf . ')'
    augroup END
    call lsp#enable()
    call lsp#activate()
    return 1
endfunction

function! khan#revoke(buf) abort
    if !has_key(s:sessions, a:buf) | return | endif
    let l:session = remove(s:sessions, a:buf)
    if has_key(s:pending, a:buf) | call remove(s:pending, a:buf) | endif
    " Remove matching before stopping: the client must not re-open unrelated files.
    let l:info = lsp#get_server_info(l:session.name)
    let l:info.allowlist = []
    call lsp#stop_server(l:session.name)
    call setbufvar(a:buf, 'khan_session', {})
endfunction

function! khan#session_active(buf) abort
    return has_key(s:sessions, a:buf)
endfunction

function! khan#stop() abort
    call khan#revoke(bufnr('%'))
    setlocal filetype=khan syntax=khan nomodeline
endfunction

function! s:text(buf) abort
    return join(lsp#utils#buffer#_get_lines(a:buf), "\n")
endfunction

function! s:current(snapshot) abort
    return bufexists(a:snapshot.buf) && bufloaded(a:snapshot.buf) && bufnr('%') == a:snapshot.buf
                \ && get(s:sessions, a:snapshot.buf, {}) ==# a:snapshot.session
                \ && lsp#is_server_running(a:snapshot.session.name)
                \ && get(s:connections, a:snapshot.session.name, -1) == a:snapshot.connection
                \ && lsp#utils#get_buffer_uri(a:snapshot.buf) ==# a:snapshot.session.uri
                \ && getbufvar(a:snapshot.buf, 'changedtick') == a:snapshot.tick
                \ && getbufvar(a:snapshot.buf, '&filetype') ==# a:snapshot.session.filetype
                \ && getbufvar(a:snapshot.buf, '&endofline') == a:snapshot.eol
                \ && getbufvar(a:snapshot.buf, '&fixendofline') == a:snapshot.fixeol
                \ && getbufvar(a:snapshot.buf, '&binary') == a:snapshot.binary
                \ && getbufvar(a:snapshot.buf, '&fileformat') ==# a:snapshot.fileformat
                \ && s:text(a:snapshot.buf) ==# a:snapshot.text
endfunction

function! s:observe(session, server, data) abort
    if a:server !=# a:session.name || get(s:sessions, a:session.buf, {}) !=# a:session | return | endif
    let l:response = get(a:data, 'response', {})
    if get(get(a:data, 'request', {}), 'method', '') ==# 'initialize' && !has_key(l:response, 'error')
        let s:connections[a:server] += 1
        let s:versions[a:server] = 0
        call setbufvar(a:session.buf, 'khan_document_version', 0)
        return
    endif
    if get(l:response, 'method', '') !=# 'textDocument/publishDiagnostics' | return | endif
    let l:params = get(l:response, 'params', {})
    if get(l:params, 'uri', '') !=# a:session.uri | return | endif
    let l:version = get(l:params, 'version', -1)
    if type(l:version) != v:t_number || l:version < s:versions[a:server] | return | endif
    let s:versions[a:server] = l:version
    call setbufvar(a:session.buf, 'khan_document_version', l:version)
    if has_key(s:pending, a:session.buf) && s:current(s:pending[a:session.buf])
        " vim-lsp flushes didChange before this request. The compiler publishes
        " its wire version before the formatting reply on the same channel.
        let s:pending[a:session.buf].version = l:version
    endif
endfunction

function! s:utf16(text) abort
    let l:units = 0
    for l:char in str2list(a:text, 1)
        let l:units += l:char > 0xffff ? 2 : 1
    endfor
    return l:units
endfunction

function! s:formatted(snapshot, data) abort
    if !has_key(s:pending, a:snapshot.buf) || s:pending[a:snapshot.buf] isnot a:snapshot | return | endif
    call remove(s:pending, a:snapshot.buf)
    if !s:current(a:snapshot) || a:snapshot.version != get(s:versions, a:snapshot.session.name, -1)
        call s:format_fail(a:snapshot, 'discarded stale formatting response (buffer/version/session changed)')
        return
    endif
    let l:response = get(a:data, 'response', {})
    if has_key(l:response, 'error')
        call s:format_fail(a:snapshot, 'formatting failed: ' . get(l:response.error, 'message', 'client/server error'))
        return
    endif
    let l:edits = get(l:response, 'result', v:null)
    if type(l:edits) != v:t_list || len(l:edits) > 1
        call s:format_fail(a:snapshot, 'unsupported formatting response; expected [] or one whole-document TextEdit')
        return
    endif
    if empty(l:edits) | let b:khan_format_status = 'unchanged' | let b:khan_last_error = '' | return | endif
    let l:lines = split(a:snapshot.text, '\r\n\|\r\|\n', 1)
    let l:expected = {'start': {'line': 0, 'character': 0},
                \ 'end': {'line': len(l:lines) - 1, 'character': s:utf16(l:lines[-1])}}
    let l:edit = l:edits[0]
    if type(l:edit) != v:t_dict || get(l:edit, 'range', {}) !=# l:expected
                \ || type(get(l:edit, 'newText', v:null)) != v:t_string || l:edit.newText =~# "\r"
                \ || strlen(l:edit.newText) > 1024 * 1024
        call s:format_fail(a:snapshot, 'invalid whole-document UTF-16 range or replacement text')
        return
    endif
    if l:edit.newText ==# a:snapshot.text | let b:khan_format_status = 'unchanged' | let b:khan_last_error = '' | return | endif
    if !&l:modifiable || &l:readonly | call s:format_fail(a:snapshot, 'buffer is not editable') | return | endif
    let l:view = winsaveview()
    let l:new = split(l:edit.newText, "\n", 1)
    let l:eol = !empty(l:edit.newText) && l:edit.newText[-1:] ==# "\n"
    if a:snapshot.client_eol
        if !l:eol | call s:format_fail(a:snapshot, 'replacement conflicts with configured end-of-line policy') | return | endif
        call remove(l:new, -1)
    endif
    if empty(l:new) | let l:new = [''] | endif
    " Start a distinct undo block, then join any line removal to that block.
    let &l:undolevels = &l:undolevels
    call setline(1, l:new)
    if line('$') > len(l:new)
        undojoin
        call deletebufline(a:snapshot.buf, len(l:new) + 1, '$')
    endif
    " Keep EOL metadata unchanged. With noeol/nofixeol, a final empty line
    " represents the returned trailing LF and is part of ordinary text undo.
    call winrestview(l:view)
    let b:khan_format_status = 'applied'
    let b:khan_last_error = ''
endfunction

function! khan#format() abort
    let l:buf = bufnr('%')
    if !has_key(s:sessions, l:buf) | return s:fail('no explicit Khan session; use KhanLspStart') | endif
    let l:session = s:sessions[l:buf]
    if !lsp#is_server_running(l:session.name) || s:versions[l:session.name] < 1
        return s:fail('server unavailable/not synchronized; wait for initialization and diagnostics')
    endif
    if !get(lsp#get_server_capabilities(l:session.name), 'documentFormattingProvider', 0)
        return s:fail('server does not advertise textDocument/formatting')
    endif
    let l:snapshot = {'buf': l:buf, 'session': deepcopy(l:session), 'text': s:text(l:buf),
                \ 'tick': b:changedtick, 'version': s:versions[l:session.name],
                \ 'connection': s:connections[l:session.name],
                \ 'eol': &l:endofline, 'fixeol': &l:fixendofline, 'binary': &l:binary,
                \ 'client_eol': lsp#utils#buffer#_get_fixendofline(l:buf), 'fileformat': &l:fileformat}
    if strlen(l:snapshot.text) > 1024 * 1024 | return s:fail('source exceeds 1 MiB') | endif
    let s:pending[l:buf] = l:snapshot
    let b:khan_format_status = 'pending'
    call lsp#send_request(l:session.name, {'bufnr': l:buf, 'method': 'textDocument/formatting',
                \ 'params': {'textDocument': {'uri': l:session.uri}, 'options': {'tabSize': 4, 'insertSpaces': v:true}},
                \ 'on_notification': function('s:formatted', [l:snapshot])})
    return 1
endfunction

function! khan#indent(lnum) abort
    if a:lnum <= 1 | return 0 | endif
    let l:depth = 0
    let l:quoted = 0
    let l:escaped = 0
    for l:line in getline(1, a:lnum - 1)
        for l:char in split(l:line, '\zs')
            if l:escaped | let l:escaped = 0 | continue | endif
            if l:quoted && l:char ==# '\' | let l:escaped = 1 | continue | endif
            if l:char ==# '"' | let l:quoted = !l:quoted | continue | endif
            if l:quoted | continue | endif
            if l:char ==# '#' | break | endif
            if l:char ==# '{' || l:char ==# '[' | let l:depth += 1 | endif
            if l:char ==# '}' || l:char ==# ']' | let l:depth = max([0, l:depth - 1]) | endif
        endfor
    endfor
    if !l:quoted && getline(a:lnum) =~# '^\s*[}\]]' | let l:depth -= 1 | endif
    return max([0, l:depth]) * 4
endfunction
