" Actual Vim + Vimspector harness for a native executable under `gdb --interpreter=dap`
" (behind editors/dap-guard.py); never substitutes a client or adapter.
" Run by run_dap_native.py inside a pty: vim --clean -N -S vim-dap-native-runtime.vim
" Every expected line/value comes from expect.json, which run_dap_native.py derives from the
" fixture text and the DWARF line table, never from the client or the debugger.
set nocompatible encoding=utf-8 hidden modeline
let s:case = $KHAN_DAP_CASE
let s:expect = json_decode(join(readfile(s:case . '/expect.json'), "\n"))
let s:scenario = s:expect.scenario
let s:log = s:case . '/gdb-transcript.jsonl'
let s:client_log = s:case . '/client-transcript.jsonl'
let s:receipt = {'scenario': s:scenario, 'status': 'fail', 'checks': [], 'observed': {}}

function! s:check(name, expected, observed) abort
    let l:ok = a:expected ==# a:observed
    call add(s:receipt.checks, {'name': a:name, 'expected': a:expected, 'observed': a:observed, 'ok': l:ok})
    if !l:ok
        throw 'check failed: ' . a:name . ': expected ' . string(a:expected) . ' observed ' . string(a:observed)
    endif
endfunction

function! s:note(name, value) abort
    let s:receipt.observed[a:name] = a:value
endfunction

function! s:pump(ms) abort
    let l:until = reltime()
    while reltimefloat(reltime(l:until)) * 1000 < a:ms
        sleep 20m
    endwhile
endfunction

function! s:wait(name, expression) abort
    let l:start = reltime()
    while reltimefloat(reltime(l:start)) < 20 && !eval(a:expression)
        sleep 20m
    endwhile
    if !eval(a:expression)
        throw 'timeout: ' . a:name
    endif
endfunction

" Text of the first buffer whose name matches the Vimspector view name.
function! s:view(name) abort
    for l:b in getbufinfo()
        if l:b.name =~# '\<vimspector\.' . a:name . '\['
            return getbufline(l:b.bufnr, 1, '$')
        endif
    endfor
    return []
endfunction

function! s:all_views_text() abort
    let l:text = []
    for l:b in getbufinfo()
        if l:b.name =~# '\<vimspector\.'
            let l:text += getbufline(l:b.bufnr, 1, '$')
        endif
    endfor
    return l:text
endfunction

function! s:frames() abort
    let l:frames = []
    for l:line in s:view('StackTrace')
        let l:m = matchlist(l:line, '^\s*\(\d\+\): \(.\{-}\)@\(.\{-}\):\(\d\+\)\s*$')
        if !empty(l:m)
            call add(l:frames, [l:m[2], l:m[3], str2nr(l:m[4])])
        endif
    endfor
    return l:frames
endfunction

function! s:locals() abort
    let l:vars = {}
    for l:line in s:view('Variables')
        let l:m = matchlist(l:line, '^\s*[-+*]\+\s*\(\w\+\): \(.*\)$')
        if !empty(l:m) && l:m[1] !=# 'Scope'
            let l:vars[l:m[1]] = l:m[2]
        endif
    endfor
    return l:vars
endfunction

function! s:pc_lines() abort
    let l:lines = []
    for l:placed in sign_getplaced(s:program_buf(), {'group': 'VimspectorCode'})
        for l:sign in l:placed.signs
            call add(l:lines, l:sign.lnum)
        endfor
    endfor
    return l:lines
endfunction

function! s:program_buf() abort
    return bufnr(s:expect.source)
endfunction

function! s:bp_signs() abort
    let l:found = []
    for l:placed in sign_getplaced(s:program_buf(), {'group': 'VimspectorBP'})
        for l:sign in l:placed.signs
            call add(l:found, [l:sign.lnum, l:sign.name])
        endfor
    endfor
    return l:found
endfunction

function! s:server_bps() abort
    return json_decode(py3eval('__import__("json").dumps(_vimspector_session._breakpoints._line_breakpoints)'))
endfunction

function! s:log_lines() abort
    return filereadable(s:log) ? readfile(s:log) : []
endfunction

function! s:adapter_pid() abort
    for l:line in s:log_lines()
        let l:entry = json_decode(l:line)
        if get(l:entry, 'meta', '') ==# 'start'
            return l:entry.adapter_pid
        endif
    endfor
    return 0
endfunction

function! s:adapter_exited() abort
    for l:line in s:log_lines()
        if l:line =~# '"meta":"exit"'
            return json_decode(l:line)
        endif
    endfor
    return {}
endfunction

function! s:messages() abort
    return split(execute('messages'), "\n")
endfunction

function! s:tail(list, count) abort
    return len(a:list) > a:count ? a:list[-a:count :] : a:list
endfunction

function! s:text_has(lines, needle) abort
    for l:line in a:lines
        if stridx(l:line, a:needle) >= 0
            return 1
        endif
    endfor
    return 0
endfunction


function! s:setup(with_client) abort
    let &runtimepath = $KHAN_EDITOR_VIM . ',' . &runtimepath
    if a:with_client
        let &runtimepath = $KHAN_DAP_VIMSPECTOR . ',' . &runtimepath
    endif
    runtime plugin/khan.vim
    runtime plugin/khan_native_debug.vim
    if a:with_client
        runtime plugin/vimspector.vim
    endif
    filetype plugin indent on
    syntax enable
    call s:configure()
    execute 'edit ' . fnameescape(s:expect.source)
    call s:check('filetype', 'khan', &filetype)
    call s:check('modeline-denied', 0, &shiftwidth == 99)
endfunction

function! s:configure() abort
    let g:khan_native_debug_python = $KHAN_DAP_TEE
    let g:khan_native_debug_guard = $KHAN_DAP_GUARD
    let g:khan_native_debug_gdb = $KHAN_DAP_TEE
    let g:khan_native_debug_program = s:expect.program
    let g:khan_native_debug_source_root = s:expect.root
endfunction

function! s:toggle_at(line, ...) abort
    execute 'buffer ' . s:program_buf()
    call cursor(a:line, 1)
    call call('vimspector#ToggleBreakpoint', a:000)
endfunction

function! s:start() abort
    KhanNativeDebugStart
    call s:check('start-error', '', get(g:, 'khan_native_debug_last_error', ''))
endfunction

function! s:start_and_wait_stop() abort
    call s:start()
    call s:wait('stop at breakpoint', 'len(s:frames()) > 0 && s:text_has(s:view("StackTrace"), "paused")')
    call s:wait('arguments drawn', 'has_key(s:locals(), s:expect.param)')
endfunction

function! s:first_frames(count) abort
    return s:frames()[0 : a:count - 1]
endfunction

function! s:expect_frames() abort
    return [[s:expect.callee, s:expect.file, s:expect.bp_line], [s:expect.caller, s:expect.file, s:expect.call_line]]
endfunction

function! s:finish_session() abort
    call vimspector#Continue()
    call s:wait('program output', 's:text_has(s:view("Console"), s:expect.output)')
    call s:wait('thread terminated', 's:text_has(s:view("StackTrace"), "(terminated)")')
endfunction

function! s:end() abort
    KhanNativeDebugStop
    call s:wait('adapter exit after stop', '!empty(s:adapter_exited())')
    call s:note('gdb_exit', s:adapter_exited())
endfunction

function! s:scenario_session() abort
    call s:setup(1)
    call s:toggle_at(s:expect.bp_line)
    call s:check('breakpoint sign before launch', [[s:expect.bp_line, 'vimspectorBP']], s:bp_signs())
    call s:start_and_wait_stop()
    call s:check('stack frames', s:expect_frames(), s:first_frames(2))
    call s:check('program counter line', [s:expect.bp_line], s:pc_lines())
    call s:check('named parameter value', s:expect.param_value, s:locals()[s:expect.param])
    let l:bps = s:server_bps()[s:expect.source]
    call s:check('debugger verified the breakpoint', v:true, l:bps[0].server_bp['0'].verified)
    call s:check('breakpoint sign after verification', [[s:expect.bp_line, 'vimspectorBP']], s:bp_signs())
    call s:note('stack_buffer', s:view('StackTrace'))
    call s:note('variables_buffer', s:view('Variables')[0:8])
    call vimspector#StepOver()
    call s:wait('step', 'len(s:frames()) > 0 && s:frames()[0] ==# [s:expect.caller, s:expect.file, s:expect.after_line]')
    call s:check('step lands on the line after the call', [s:expect.caller, s:expect.file, s:expect.after_line], s:frames()[0])
    call s:check('step program counter', [s:expect.after_line], s:pc_lines())
    call s:note('stack_buffer_after_step', s:view('StackTrace'))
    call s:finish_session()
    call s:check('output seen in client', 1, s:text_has(s:view('Console'), s:expect.output))
    call s:note('console_buffer', s:view('Console'))
    call s:end()
endfunction

function! s:scenario_unverified() abort
    call s:setup(1)
    call s:toggle_at(s:expect.nocode_line)
    call s:toggle_at(s:expect.bp_line)
    call s:start_and_wait_stop()
    let l:bps = s:server_bps()[s:expect.source]
    call s:check('breakpoint lines', [s:expect.nocode_line, s:expect.bp_line], [l:bps[0].line, l:bps[1].line])
    call s:check('debugger did not verify the line without code', v:false, l:bps[0].server_bp['0'].verified)
    call s:check('debugger verified the statement line', v:true, l:bps[1].server_bp['0'].verified)
    call s:check('client shows the no-code breakpoint unverified and the other verified',
                \ [[s:expect.bp_line, 'vimspectorBP'], [s:expect.nocode_line, 'vimspectorBPDisabled']], sort(s:bp_signs(), {a, b -> a[0] - b[0]}))
    call s:check('the stop is at the verified breakpoint only', s:expect_frames(), s:first_frames(2))
    call s:note('server_bp_nocode', l:bps[0].server_bp)
    call s:note('server_bp_statement', l:bps[1].server_bp)
    call s:finish_session()
    call s:check('only one stop happened', 1, len(filter(s:view('Output:server'), 'v:val =~# "Paused in thread"')))
    call s:end()
endfunction

" Source-integrity refusals (the guard compares the executable's recorded source hash with --source before GDB exists).
" Both scenarios must end with a failed launch answered `source_integrity_failed`: no stop, no program counter, no output.
function! s:integrity_refused() abort
    call s:setup(1)
    call s:toggle_at(s:expect.bp_line)
    KhanNativeDebugStart
    call s:check('start-error', '', get(g:, 'khan_native_debug_last_error', ''))
    call s:wait('the guard refused the launch', 'filereadable(s:client_log) && join(readfile(s:client_log), "\n") =~# "source_integrity_failed"')
    call s:pump(1500)
    call s:check('no stop happened', 0, len(filter(s:view('Output:server'), 'v:val =~# "Paused in thread"')))
    call s:check('no stack frames', [], s:frames())
    call s:check('no program counter', [], s:pc_lines())
    call s:check('no program output', 0, s:text_has(s:view('Console'), s:expect.output))
    call s:note('console_buffer', s:view('Console'))
    call s:note('server_output', s:view('Output:server'))
    KhanNativeDebugStop
    " No GDB exists, so the adapter's exit is the guard's own, recorded in the client-side transcript.
    call s:wait('guard exit after the refusal', 'filereadable(s:client_log) && join(readfile(s:client_log), "\n") =~# ''"meta":"exit","returncode":0''')
endfunction

function! s:scenario_no_debug_info() abort
    " The executable was built without --native-debug: it has no Khan compile unit to verify the source against.
    call s:integrity_refused()
endfunction

function! s:scenario_source_newer() abort
    call s:setup(1)
    call s:toggle_at(s:expect.bp_line)
    let g:khan_native_debug_last_error = ''
    KhanNativeDebugStart
    call s:check('refused: source newer than the executable', 1,
                \ stridx(get(g:, 'khan_native_debug_last_error', ''), 'newer than the executable') >= 0)
    call s:check('no adapter process was spawned', 0, filereadable(s:client_log))
    call s:note('message', g:khan_native_debug_last_error)
endfunction

function! s:scenario_source_mismatch() abort
    " The source was edited after the build (mtime restored to before the executable's, so the launcher's own
    " timestamp check passes): the guard's hash comparison refuses it.
    call s:integrity_refused()
endfunction

function! s:scenario_guarded() abort
    call s:setup(1)
    call s:toggle_at(s:expect.bp_line)
    call s:toggle_at(s:expect.call_line, {'condition': s:expect.param . ' == ' . s:expect.param_value})
    call s:toggle_at(s:expect.after_line, {'logMessage': 'reached'})
    call s:start_and_wait_stop()
    let l:bps = s:server_bps()[s:expect.source]
    call s:check('conditional breakpoint not verified by the guard', v:false, l:bps[1].server_bp['0'].verified)
    call s:check('log point not verified by the guard', v:false, l:bps[2].server_bp['0'].verified)
    call s:note('server_bp_condition', l:bps[1].server_bp)
    call s:note('server_bp_logpoint', l:bps[2].server_bp)
    call s:check('condition and log point shown unverified, plain breakpoint verified',
                \ [[s:expect.bp_line, 'vimspectorBP'], [s:expect.call_line, 'vimspectorBPDisabled'],
                \ [s:expect.after_line, 'vimspectorBPDisabled']], sort(s:bp_signs(), {a, b -> a[0] - b[0]}))
    call vimspector#Evaluate(s:expect.param)
    call s:wait('evaluate refusal shown', 's:text_has(s:view("Console"), s:expect.refusal)')
    call vimspector#AddWatch(s:expect.param)
    call s:wait('watch refusal shown', 's:text_has(s:view("Watches"), s:expect.refusal)')
    call s:check('evaluate shows a refusal, not a result', 1, s:text_has(s:view('Console'), s:expect.refusal))
    call s:check('evaluate produced no value', 0, s:text_has(s:view('Console'), 'Result: ' . s:expect.param_value))
    call s:check('watch shows the refusal', 1, s:text_has(s:view('Watches'), s:expect.refusal))
    call s:check('session still stopped at the breakpoint', s:expect_frames(), s:first_frames(2))
    call s:note('console_buffer', s:view('Console'))
    call s:note('watches_buffer', s:view('Watches'))
    call s:finish_session()
    call s:check('the guarded breakpoints never stopped the program', 1, len(filter(s:view('Output:server'), 'v:val =~# "Paused in thread"')))
    call s:end()
endfunction

function! s:scenario_adapter_dies() abort
    call s:setup(1)
    call s:toggle_at(s:expect.bp_line)
    call s:start_and_wait_stop()
    let l:pid = s:adapter_pid()
    call s:check('gdb pid known from the tee log', 1, l:pid > 0)
    call system('kill -KILL ' . l:pid)
    call s:wait('client reports channel exit', 's:text_has(s:messages(), "Channel exit with status")')
    call s:wait('program counter cleared', 'empty(s:pc_lines())')
    call s:check('client says the channel exited', 1, s:text_has(s:messages(), 'Channel exit with status'))
    call s:check('no program counter after the debugger died', [], s:pc_lines())
    call s:check('no stale stack frames', [], s:frames())
    call s:note('messages_tail', s:tail(s:messages(), 6))
    KhanNativeDebugStart
    call s:check('second start refused until stop', 1, get(g:, 'khan_native_debug_last_error', '') =~# 'already active')
    KhanNativeDebugStop
endfunction

function! s:scenario_stop() abort
    call s:setup(1)
    call s:toggle_at(s:expect.bp_line)
    call s:start_and_wait_stop()
    KhanNativeDebugStop
    call s:wait('adapter exit after stop', '!empty(s:adapter_exited())')
    call s:wait('program counter cleared', 'empty(s:pc_lines())')
    call s:note('gdb_exit', s:adapter_exited())
    KhanNativeDebugStop
    call s:check('second stop refused', 1, get(g:, 'khan_native_debug_last_error', '') =~# 'no active')
endfunction

" Each refusal must happen before any process exists (the tee logs are never created).
function! s:refuse(name, fragment) abort
    let g:khan_native_debug_last_error = ''
    KhanNativeDebugStart
    call s:check(a:name . ': refused', 1, stridx(get(g:, 'khan_native_debug_last_error', ''), a:fragment) >= 0)
    call s:check(a:name . ': no adapter process was spawned', 0, filereadable(s:client_log) || filereadable(s:log))
    call add(s:receipt.observed.refusals, {'case': a:name, 'message': g:khan_native_debug_last_error})
endfunction

function! s:scenario_refusals() abort
    call s:setup(1)
    let s:receipt.observed.refusals = []
    let l:saved = {}
    for l:name in ['python', 'guard', 'gdb', 'program', 'source_root']
        let l:saved[l:name] = g:khan_native_debug_{l:name}
    endfor
    let g:khan_native_debug_python = 'relative/python3'
    call s:refuse('relative python', 'g:khan_native_debug_python to a trusted absolute executable')
    let g:khan_native_debug_python = l:saved.python
    let g:khan_native_debug_gdb = 'gdb'
    call s:refuse('relative gdb', 'g:khan_native_debug_gdb to a trusted absolute executable')
    let g:khan_native_debug_gdb = '/nonexistent/gdb'
    call s:refuse('missing gdb', 'g:khan_native_debug_gdb to a trusted absolute executable')
    let g:khan_native_debug_gdb = l:saved.gdb
    let g:khan_native_debug_guard = 'dap-guard.py'
    call s:refuse('relative guard', 'g:khan_native_debug_guard')
    let g:khan_native_debug_guard = s:expect.case . '/missing-guard.py'
    call s:refuse('missing guard', 'g:khan_native_debug_guard')
    let g:khan_native_debug_guard = l:saved.guard
    for [l:label, l:path] in [['relative program', 'native-prog'], ['missing program', s:expect.case . '/no-such-prog'],
                \ ['symlink program', s:expect.case . '/link-prog'], ['source file as program', s:expect.source],
                \ ['directory as program', s:expect.case]]
        let g:khan_native_debug_program = l:path
        call s:refuse(l:label, 'g:khan_native_debug_program must be')
    endfor
    let g:khan_native_debug_program = s:expect.case . '/gw-prog'
    call s:refuse('group-writable program', 'group- or world-writable')
    let g:khan_native_debug_program = l:saved.program
    let g:khan_native_debug_source_root = 'relative'
    call s:refuse('relative root', 'normalized absolute directory')
    let g:khan_native_debug_source_root = s:expect.case . '/sub'
    call s:refuse('source not directly in root', 'directly in g:khan_native_debug_source_root')
    let g:khan_native_debug_source_root = l:saved.source_root
    call setline(1, '# edited')
    call s:refuse('modified buffer', 'unsaved changes')
    silent! undo
    setlocal nomodified
    execute 'edit ' . fnameescape(s:expect.case . '/sub/native.kh')
    let g:khan_native_debug_source_root = s:expect.case
    call s:refuse('source in a subdirectory', 'directly in g:khan_native_debug_source_root')
    enew
    call s:refuse('no file buffer', 'saved .kh file')
    call s:check('all refusals recorded', 16, len(s:receipt.observed.refusals))
endfunction

function! s:scenario_missing_client() abort
    call s:setup(0)
    let s:receipt.observed.refusals = []
    call s:refuse('Vimspector not installed', 'Vimspector unavailable')
    call s:check('vimspector commands absent', 0, exists(':VimspectorReset'))
endfunction

try
    execute 'call s:scenario_' . substitute(s:scenario, '-', '_', 'g') . '()'
    let s:receipt.status = 'pass'
catch
    let s:receipt.error = v:exception . ' @ ' . v:throwpoint
    let s:receipt.messages = s:tail(s:messages(), 20)
endtry
let s:receipt.vim_version = v:version
let s:receipt.has = {'python3': has('python3'), 'channel': has('channel'), 'job': has('job'), 'terminal': has('terminal')}
call writefile([json_encode(s:receipt)], s:case . '/receipt.json')
if s:receipt.status !=# 'pass'
    cquit 1
endif
silent! KhanNativeDebugStop
qa!
