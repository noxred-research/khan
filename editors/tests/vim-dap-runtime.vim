" Actual Vim + Vimspector harness for `khan dap`; never substitutes a client or adapter.
" Run by run_dap.py inside a pty: vim --clean -N -S vim-dap-runtime.vim
" Every expected line/value comes from expect.json, which run_dap.py derives from the
" fixture text, never from the client or the adapter.
set nocompatible encoding=utf-8 hidden modeline
let s:case = $KHAN_DAP_CASE
let s:expect = json_decode(join(readfile(s:case . '/expect.json'), "\n"))
let s:scenario = s:expect.scenario
let s:log = s:case . '/adapter-transcript.jsonl'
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
    return bufnr(s:expect.program)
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

function! s:configure() abort
    let g:khan_debug_executable = $KHAN_DAP_EXE
    let g:khan_debug_source_root = s:expect.root
    let g:khan_debug_profile = s:expect.profile
endfunction

function! s:setup(with_client) abort
    let &runtimepath = $KHAN_EDITOR_VIM . ',' . &runtimepath
    if a:with_client
        let &runtimepath = $KHAN_DAP_VIMSPECTOR . ',' . &runtimepath
    endif
    runtime plugin/khan.vim
    runtime plugin/khan_debug.vim
    if a:with_client
        runtime plugin/vimspector.vim
    endif
    filetype plugin indent on
    syntax enable
    call s:configure()
    execute 'edit ' . fnameescape(s:expect.program)
    call s:check('filetype', 'khan', &filetype)
    call s:check('modeline-denied', 0, &shiftwidth == 99)
endfunction

function! s:toggle_at(line) abort
    execute 'buffer ' . s:program_buf()
    call cursor(a:line, 1)
    call vimspector#ToggleBreakpoint()
endfunction

function! s:start_and_wait_stop() abort
    KhanDebugStart
    call s:check('start-error', '', get(g:, 'khan_debug_last_error', ''))
    call s:wait('stop at breakpoint', 'len(s:frames()) > 0 && s:text_has(s:view("StackTrace"), "paused")')
endfunction

function! s:expect_frames(extra_caller) abort
    let l:frames = [[s:expect.callee, s:expect.file, s:expect.bp_line]]
    if a:extra_caller
        call add(l:frames, [s:expect.caller, s:expect.file, s:expect.caller_line])
    endif
    return l:frames
endfunction

function! s:scenario_session() abort
    call s:setup(1)
    call s:toggle_at(s:expect.bp_line)
    call s:check('breakpoint sign before launch', [[s:expect.bp_line, 'vimspectorBP']], s:bp_signs())
    call s:start_and_wait_stop()
    call s:wait('variables drawn', 'has_key(s:locals(), s:expect.x_name)')
    call s:check('stack frames', s:expect_frames(1), s:frames())
    call s:check('program counter line', [s:expect.bp_line], s:pc_lines())
    call s:check('local variable', s:expect.x_value, s:locals()[s:expect.x_name])
    let l:bps = s:server_bps()[s:expect.program]
    call s:check('adapter verified the breakpoint', v:true, l:bps[0].server_bp['0'].verified)
    call s:check('breakpoint sign after verification', [[s:expect.bp_line, 'vimspectorBP']], s:bp_signs())
    call s:note('stack_buffer', s:view('StackTrace'))
    call s:note('variables_buffer', s:view('Variables'))
    " Step: the callee returns mid-line in main, so the next line event is the next line.
    call vimspector#StepOver()
    call s:wait('step', 's:frames() ==# [[s:expect.caller, s:expect.file, s:expect.step_line]]')
    call s:check('step frames', [[s:expect.caller, s:expect.file, s:expect.step_line]], s:frames())
    call s:check('step program counter', [s:expect.step_line], s:pc_lines())
    call s:note('stack_buffer_after_step', s:view('StackTrace'))
    call vimspector#Continue()
    call s:wait('program output', 's:text_has(s:view("Console"), s:expect.output)')
    " Vimspector shows the exit code only with a transient :echo (not in :messages); the
    " durable client state is the thread line, and the exit code is checked on the wire.
    call s:wait('thread terminated', 's:text_has(s:view("StackTrace"), "(terminated)")')
    call s:check('output seen in client', 1, s:text_has(s:view('Console'), s:expect.output))
    call s:check('thread shown terminated in the client', 1, s:text_has(s:view('StackTrace'), '(terminated)'))
    call s:note('console_buffer', s:view('Console'))
    KhanDebugStop
    call s:wait('adapter exit after stop', '!empty(s:adapter_exited())')
    call s:note('adapter_exit', s:adapter_exited())
endfunction

function! s:scenario_unverified() abort
    call s:setup(1)
    " One breakpoint on a declaration header (the adapter cannot verify it) and one on the
    " callee statement, so the session stops while the unverified breakpoint is on screen.
    call s:toggle_at(s:expect.header_line)
    call s:toggle_at(s:expect.bp_line)
    call s:start_and_wait_stop()
    let l:bps = s:server_bps()[s:expect.program]
    call s:check('breakpoint lines', [s:expect.header_line, s:expect.bp_line], [l:bps[0].line, l:bps[1].line])
    call s:check('adapter reported the header breakpoint unverified', v:false, l:bps[0].server_bp['0'].verified)
    call s:check('adapter verified the statement breakpoint', v:true, l:bps[1].server_bp['0'].verified)
    call s:check('client shows the header breakpoint unverified and the other verified',
                \ [[s:expect.header_line, 'vimspectorBPDisabled'], [s:expect.bp_line, 'vimspectorBP']], s:bp_signs())
    call s:check('the stop is at the verified breakpoint only', s:expect_frames(1), s:frames())
    call s:note('server_bp_header', l:bps[0].server_bp)
    call s:note('server_bp_statement', l:bps[1].server_bp)
    call vimspector#Continue()
    call s:wait('program output', 's:text_has(s:view("Console"), s:expect.output)')
    call s:wait('thread terminated', 's:text_has(s:view("StackTrace"), "(terminated)")')
    call s:check('only one stop happened', 1, len(filter(s:view('Output:server'), 'v:val =~# "Paused in thread"')))
    KhanDebugStop
    call s:wait('adapter exit after stop', '!empty(s:adapter_exited())')
endfunction

function! s:scenario_refused() abort
    call s:setup(1)
    call s:toggle_at(s:expect.bp_line)
    call s:start_and_wait_stop()
    call s:wait('variables drawn', 'has_key(s:locals(), s:expect.x_name)')
    call vimspector#Evaluate(s:expect.x_name)
    call s:wait('evaluate refusal shown', 's:text_has(s:view("Console"), s:expect.refusal)')
    call vimspector#AddWatch(s:expect.x_name)
    call s:wait('watch refusal shown', 's:text_has(s:view("Watches"), s:expect.refusal)')
    call s:check('evaluate shows a refusal, not a result', 1, s:text_has(s:view('Console'), s:expect.refusal))
    call s:check('evaluate did not produce the value as a result', 0, s:text_has(s:view('Console'), 'Result: ' . s:expect.x_value))
    call s:check('watch shows the refusal', 1, s:text_has(s:view('Watches'), s:expect.refusal))
    call s:check('session still stopped at the breakpoint', s:expect_frames(1), s:frames())
    call s:note('console_buffer', s:view('Console'))
    call s:note('watches_buffer', s:view('Watches'))
    call vimspector#Continue()
    call s:wait('thread terminated', 's:text_has(s:view("StackTrace"), "(terminated)")')
    KhanDebugStop
    call s:wait('adapter exit after stop', '!empty(s:adapter_exited())')
endfunction

function! s:scenario_adapter_dies() abort
    call s:setup(1)
    call s:toggle_at(s:expect.bp_line)
    call s:start_and_wait_stop()
    call s:wait('variables drawn', 'has_key(s:locals(), s:expect.x_name)')
    let l:pid = s:adapter_pid()
    call s:check('adapter pid known from the tee log', 1, l:pid > 0)
    call system('kill -KILL ' . l:pid)
    call s:wait('client reports channel exit', 's:text_has(s:messages(), "Channel exit with status")')
    call s:wait('program counter cleared', 'empty(s:pc_lines())')
    call s:check('client says the channel exited', 1, s:text_has(s:messages(), 'Channel exit with status'))
    call s:check('no program counter after the adapter died', [], s:pc_lines())
    call s:check('no stale stack frames', [], s:frames())
    call s:note('messages_tail', s:tail(s:messages(), 6))
    " The session is not silently restartable: stop is required to release the owner.
    KhanDebugStart
    call s:check('second start refused until stop', 1, get(g:, 'khan_debug_last_error', '') =~# 'already active')
    KhanDebugStop
    call s:check('stop released the owner', 1, empty(s:view('StackTrace')) || empty(s:frames()))
endfunction

function! s:scenario_stop() abort
    call s:setup(1)
    call s:toggle_at(s:expect.bp_line)
    call s:start_and_wait_stop()
    call s:wait('variables drawn', 'has_key(s:locals(), s:expect.x_name)')
    KhanDebugStop
    call s:wait('adapter exit after stop', '!empty(s:adapter_exited())')
    call s:check('stop ended the adapter process', 1, !empty(s:adapter_exited()))
    call s:wait('program counter cleared', 'empty(s:pc_lines())')
    call s:check('program counter cleared', [], s:pc_lines())
    call s:note('adapter_exit', s:adapter_exited())
    KhanDebugStop
    call s:check('second stop refused', 1, get(g:, 'khan_debug_last_error', '') =~# 'no active')
endfunction

" Each refusal must happen before any process exists (the tee log is never created).
function! s:refuse(name, expected_fragment) abort
    let g:khan_debug_last_error = ''
    KhanDebugStart
    call s:check(a:name . ': refused', 1, stridx(get(g:, 'khan_debug_last_error', ''), a:expected_fragment) >= 0)
    call s:check(a:name . ': no adapter process was spawned', 0, filereadable(s:log))
    call add(s:receipt.observed.refusals, {'case': a:name, 'message': g:khan_debug_last_error})
endfunction

function! s:scenario_refusals() abort
    call s:setup(1)
    let s:receipt.observed.refusals = []
    let l:profile = g:khan_debug_profile
    for l:bad in s:expect.bad_profiles
        let g:khan_debug_profile = l:bad
        call s:refuse('profile ' . l:bad, 'unsupported or unset g:khan_debug_profile')
    endfor
    let g:khan_debug_profile = ''
    call s:refuse('unset profile', 'unsupported or unset g:khan_debug_profile')
    let g:khan_debug_profile = l:profile
    let l:exe = g:khan_debug_executable
    let g:khan_debug_executable = 'relative/khan'
    call s:refuse('relative executable', 'trusted absolute executable')
    let g:khan_debug_executable = '/nonexistent/khan'
    call s:refuse('missing executable', 'trusted absolute executable')
    let g:khan_debug_executable = l:exe
    let l:root = g:khan_debug_source_root
    let g:khan_debug_source_root = s:expect.other_root
    call s:refuse('source outside root', 'outside g:khan_debug_source_root')
    let g:khan_debug_source_root = 'relative'
    call s:refuse('relative root', 'normalized absolute directory')
    let g:khan_debug_source_root = l:root
    call setline(1, '# edited') | " unsaved change
    call s:refuse('modified buffer', 'unsaved changes')
    silent! undo
    setlocal nomodified
    enew
    call s:refuse('no file buffer', 'saved .kh file')
    execute 'buffer ' . s:program_buf()
    call s:check('all refusals recorded', s:expect.refusal_count, len(s:receipt.observed.refusals))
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
silent! KhanDebugStop
qa!
