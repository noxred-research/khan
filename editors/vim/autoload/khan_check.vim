" Explicit compiler diagnostics from the saved file: `khan check FILE --diagnostics`.
" This is the documented CLI fallback, not a second analysis owner. It never runs
" automatically, never reads unsaved text, never starts while the LSP grant of this
" buffer is active, and uses no shell: the argument vector is a literal list that
" the user configured (a trusted absolute executable), plus fixed arguments.
let s:profiles = ['legacy', 'row-effects-experiment-0', 'annotated-generics-experiment-0']
let s:max_bytes = 1048576
let s:timeout_ms = 20000

function! s:fail(message) abort
    let b:khan_check_status = 'refused'
    let b:khan_last_error = a:message
    echohl ErrorMsg | echom 'Khan: ' . a:message | echohl None
    return 0
endfunction

function! s:on_out(state, channel, message) abort
    let a:state.bytes += len(a:message) + 1
    if a:state.bytes > s:max_bytes
        let a:state.over = 1
    elseif !a:state.over
        call add(a:state.out, a:message)
    endif
endfunction

function! s:on_err(state, channel, message) abort
    if len(a:state.err) < 20
        call add(a:state.err, a:message[:300])
    endif
endfunction

function! s:on_exit(state, job, status) abort
    let a:state.code = a:status
    let a:state.exited = 1
endfunction

function! s:on_close(state, channel) abort
    let a:state.closed = 1
endfunction

" Run argv without a shell; returns {code, out, err, over, timeout}.
function! s:capture(argv, timeout_ms) abort
    let l:state = {'out': [], 'err': [], 'bytes': 0, 'over': 0, 'code': -1, 'exited': 0, 'closed': 0}
    let l:job = job_start(a:argv, {'in_io': 'null', 'out_mode': 'nl', 'err_mode': 'nl',
                \ 'out_cb': function('s:on_out', [l:state]), 'err_cb': function('s:on_err', [l:state]),
                \ 'exit_cb': function('s:on_exit', [l:state]), 'close_cb': function('s:on_close', [l:state]),
                \ 'stoponexit': 'kill'})
    if job_status(l:job) ==# 'fail'
        let l:state.timeout = 0
        let l:state.spawn_failed = 1
        return l:state
    endif
    let l:started = reltime()
    while !(l:state.exited && l:state.closed) && !l:state.over
                \ && reltimefloat(reltime(l:started)) * 1000 < a:timeout_ms
        sleep 5m
    endwhile
    let l:state.timeout = !(l:state.exited && l:state.closed) && !l:state.over
    if !l:state.exited
        call job_stop(l:job, 'kill')
    endif
    return l:state
endfunction

function! khan_check#run() abort
    if !has('channel') || !has('job') || !has('patch-9.2.0') || &encoding !=# 'utf-8'
        return s:fail('requires actual Vim 9.2 with +channel, +job and encoding=utf-8')
    endif
    if &filetype !~# '^khan\%(\.lsp\d\+\)\?$'
        return s:fail('not a Khan buffer')
    endif
    if khan#session_active(bufnr('%'))
        return s:fail('the LSP grant of this buffer is the diagnostic owner; KhanLspStop before KhanCheck')
    endif
    let l:argv = deepcopy(get(g:, 'khan_check_command', []))
    let l:profile = get(g:, 'khan_check_profile', '')
    if type(l:argv) != v:t_list || empty(l:argv) || len(filter(copy(l:argv), 'type(v:val) != v:t_string'))
                \ || l:argv[0] !~# '^/' || !executable(l:argv[0])
        return s:fail('set g:khan_check_command to a trusted absolute executable plus argument list')
    endif
    if index(s:profiles, l:profile) < 0
        return s:fail('set an explicit supported g:khan_check_profile')
    endif
    let l:path = expand('%:p')
    if empty(l:path) || !filereadable(l:path) || l:path !~# '^/[!-~]*$' || l:path =~# '^-'
        return s:fail('only a saved local file with a plain absolute path can be checked')
    endif
    if &modified
        return s:fail('buffer has unsaved changes; khan check reads the saved file only (save, or use the LSP session for unsaved text)')
    endif
    let l:bufnr = bufnr('%')
    " The budget can be lowered by configuration, never raised.
    let l:timeout = get(g:, 'khan_check_timeout_ms', s:timeout_ms)
    let l:timeout = type(l:timeout) == v:t_number && l:timeout > 0 ? min([l:timeout, s:timeout_ms]) : s:timeout_ms
    let l:result = s:capture(l:argv + ['check', l:path, '--diagnostics', '--language-profile', l:profile], l:timeout)
    if get(l:result, 'spawn_failed', 0)
        return s:fail('khan check could not be started')
    endif
    if l:result.over || l:result.timeout
        return s:fail('khan check exceeded its output/time budget; no diagnostics were taken from it')
    endif
    " Exit 0: no diagnostics. Exit 1 with a report: diagnostics. Anything else is
    " a visible compiler failure, never an empty success.
    try
        let l:report = json_decode(join(l:result.out, "\n"))
    catch
        let l:report = {}
    endtry
    if type(l:report) != v:t_dict || get(l:report, 'kind', '') !=# 'khan-diagnostic-report'
                \ || type(get(l:report, 'diagnostics', 0)) != v:t_list
                \ || get(l:report, 'span_encoding', '') !=# 'utf-8-bytes'
                \ || !(l:result.code == 0 || l:result.code == 1)
                \ || (l:result.code == 0) != empty(l:report.diagnostics)
        let l:detail = empty(l:result.err) ? 'no diagnostic report' : l:result.err[0]
        return s:fail('khan check failed (exit ' . l:result.code . '): ' . l:detail)
    endif
    let l:items = []
    for l:diagnostic in l:report.diagnostics
        let l:offset = l:diagnostic.span.start
        let l:line = byte2line(l:offset + 1)
        if l:line < 1
            let l:line = line('$')
        endif
        let l:column = max([1, l:offset - line2byte(l:line) + 2])
        let l:text = l:diagnostic.code . ': ' . split(l:diagnostic.message, "\n")[0]
        call add(l:items, {'bufnr': l:bufnr, 'lnum': l:line, 'col': l:column, 'type': 'E', 'text': l:text,
                    \ 'user_data': {'code': l:diagnostic.code, 'start': l:offset, 'end': l:diagnostic.span.end}})
    endfor
    let l:title = 'khan check, saved file ' . l:path . ' (' . l:profile . ')'
    call setqflist([], ' ', {'title': l:title, 'items': l:items})
    let b:khan_check_status = empty(l:items) ? 'clean' : 'diagnostics'
    let b:khan_check_snapshot = l:path
    let b:khan_check_count = len(l:items)
    let b:khan_last_error = ''
    echom 'Khan: ' . len(l:items) . ' diagnostic(s) from the saved file ' . l:path
    return 1
endfunction
