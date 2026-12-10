" Vimspector launcher for a `scalar-dwarf-native-v1` executable under `gdb --interpreter=dap`,
" behind editors/dap-guard.py. Reviewed against Vimspector c93e59598a361582da2f7796a9aab63c91e2be7b.
"
" Starting a session RUNS the native executable under GDB (ptrace). That is the consent given
" by :KhanNativeDebugStart; nothing else is started. GDB's DAP server can also run code on
" request (evaluate, conditions, log points, set-variable ...); the guard refuses every such
" request, so only that explicit start executes anything.
"
" Trust model: five explicit user variables, set in reviewed user configuration, never from a
" project: absolute python3, absolute dap-guard.py, absolute gdb, the absolute built executable
" and the absolute source root. The adapter argv is one literal list (no shell, no gadget
" install, no project .vimspector.json: an ad hoc configuration is passed).
let s:active = 0
let s:gdb_options = ['--interpreter=dap', '-nx', '-nh',
            \ '-iex', 'set auto-load off', '-iex', 'set debuginfod enabled off',
            \ '-iex', 'set startup-with-shell off', '-iex', 'set may-call-functions off']

function! s:fail(message) abort
    let g:khan_native_debug_last_error = a:message
    echohl ErrorMsg | echom 'KhanNativeDebug: ' . a:message | echohl None
    return 0
endfunction

" Vimspector expands ${...} in configuration strings, so `$` could not reach the adapter as
" written. Control characters never belong in an argv path.
function! s:plain_absolute(path) abort
    return type(a:path) == v:t_string && a:path =~# '^/' && a:path !~# '[[:cntrl:]$]'
                \ && a:path !~# '//' && a:path !~# '/\.\.\?\%(/\|$\)' && a:path !~# '/$'
endfunction

function! s:plain_file(path) abort
    return s:plain_absolute(a:path) && filereadable(a:path) && resolve(a:path) ==# a:path
endfunction

function! khan_native_debug#start() abort
    let g:khan_native_debug_last_error = ''
    if !has('python3') || !has('channel') || !has('job') || !has('patch-9.0.0') || &encoding !=# 'utf-8'
        return s:fail('requires actual Vim 9 with +python3, +channel, +job and encoding=utf-8 (Vimspector client)')
    endif
    if exists(':VimspectorReset') != 2 || empty(globpath(&runtimepath, 'autoload/vimspector.vim'))
        return s:fail('Vimspector unavailable; install the reviewed client separately (no fallback client, no installer run)')
    endif
    if s:active
        return s:fail('a Khan native debug session is already active; KhanNativeDebugStop first (one DAP owner per session)')
    endif
    let l:python = get(g:, 'khan_native_debug_python', '')
    let l:guard = get(g:, 'khan_native_debug_guard', '')
    let l:gdb = get(g:, 'khan_native_debug_gdb', '')
    let l:program = get(g:, 'khan_native_debug_program', '')
    let l:root = get(g:, 'khan_native_debug_source_root', '')
    for [l:name, l:path] in [['python', l:python], ['gdb', l:gdb]]
        if !s:plain_absolute(l:path) || !executable(l:path) || isdirectory(l:path)
            return s:fail('set g:khan_native_debug_' . l:name . ' to a trusted absolute executable path')
        endif
    endfor
    if !s:plain_file(l:guard)
        return s:fail('set g:khan_native_debug_guard to the reviewed absolute dap-guard.py path')
    endif
    if !s:plain_file(l:program) || !executable(l:program) || isdirectory(l:program)
        return s:fail('g:khan_native_debug_program must be an absolute, non-symlink, executable regular file')
    endif
    let l:perm = getfperm(l:program)
    if l:perm[4] ==# 'w' || l:perm[7] ==# 'w'
        return s:fail('the program is group- or world-writable; refusing to debug it')
    endif
    if !s:plain_absolute(l:root) || !isdirectory(l:root)
        return s:fail('set g:khan_native_debug_source_root to a normalized absolute directory')
    endif
    if &buftype !=# '' || bufname('%') ==# '' || fnamemodify(bufname('%'), ':e') !=# 'kh'
        return s:fail('the current buffer must be a saved .kh file')
    endif
    if &modified
        return s:fail('the buffer has unsaved changes; the debugger maps lines of the file on disk, save first')
    endif
    let l:source = fnamemodify(bufname('%'), ':p')
    if !s:plain_file(l:source) || fnamemodify(l:source, ':h') !=# l:root
        return s:fail('the source must be a plain absolute .kh file directly in g:khan_native_debug_source_root')
    endif
    if getftime(l:source) > getftime(l:program)
        return s:fail('the source file is newer than the executable; rebuild with --native-debug before debugging')
    endif
    let l:argv = [l:python, l:guard, '--program', l:program, '--cwd', l:root, '--source', l:source, '--', l:gdb] + s:gdb_options
    let l:configuration = {'khan-native': {
                \ 'adapter': {'name': 'khan-native-gdb', 'command': l:argv, 'cwd': l:root, 'env': {}},
                \ 'configuration': {'request': 'launch', 'program': l:program, 'cwd': l:root},
                \ 'breakpoints': {}}}
    augroup khan_native_debug
        autocmd!
        autocmd User VimspectorDebugEnded call khan_native_debug#ended()
    augroup END
    let s:active = 1
    try
        call vimspector#LaunchWithConfigurations(l:configuration)
    catch
        let s:active = 0
        return s:fail('Vimspector refused the launch: ' . v:exception)
    endtry
    return 1
endfunction

function! khan_native_debug#ended() abort
    let s:active = 0
endfunction

function! khan_native_debug#stop() abort
    if !s:active
        return s:fail('no active Khan native debug session')
    endif
    call vimspector#Reset()
    return 1
endfunction
