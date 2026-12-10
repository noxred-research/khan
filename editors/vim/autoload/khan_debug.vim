" Thin Vimspector launcher for `khan dap`. Reviewed against Vimspector release commit
" c93e59598a361582da2f7796a9aab63c91e2be7b (editors/vimspector-pin-v1.json).
"
" Trust model: the executable, the source root and the profile come from three explicit
" user variables set in reviewed user configuration (never from a project file).
" The adapter argv is one literal list handed to Vimspector's job start: no shell,
" no .vimspector.json (an ad hoc configuration is passed, so Vimspector never reads one),
" no gadget installation, no hook. Breakpoints are set only with Vimspector's own toggles.
let s:profiles = ['legacy', 'row-effects-experiment-0', 'annotated-generics-experiment-0']
let s:active = 0

function! s:fail(message) abort
    let g:khan_debug_last_error = a:message
    echohl ErrorMsg | echom 'KhanDebug: ' . a:message | echohl None
    return 0
endfunction

" Vimspector expands ${...} in every configuration string, so a path carrying `$` would not
" reach the adapter as written. Control characters never belong in an argv path.
function! s:plain_absolute(path) abort
    return type(a:path) == v:t_string && a:path =~# '^/' && a:path !~# '[[:cntrl:]$]'
                \ && a:path !~# '//' && a:path !~# '/\.\.\?\%(/\|$\)' && (a:path ==# '/' || a:path !~# '/$')
endfunction

function! khan_debug#start() abort
    let g:khan_debug_last_error = ''
    if !has('python3') || !has('channel') || !has('job') || !has('patch-9.0.0') || &encoding !=# 'utf-8'
        return s:fail('requires actual Vim 9 with +python3, +channel, +job and encoding=utf-8 (Vimspector client)')
    endif
    if exists(':VimspectorReset') != 2 || empty(globpath(&runtimepath, 'autoload/vimspector.vim'))
        return s:fail('Vimspector unavailable; install the reviewed client separately (no fallback client, no installer run)')
    endif
    if s:active
        return s:fail('a Khan debug session is already active; KhanDebugStop first (one DAP owner per session)')
    endif
    let l:exe = get(g:, 'khan_debug_executable', '')
    let l:root = get(g:, 'khan_debug_source_root', '')
    let l:profile = get(g:, 'khan_debug_profile', '')
    if !s:plain_absolute(l:exe) || !executable(l:exe)
        return s:fail('set g:khan_debug_executable to a trusted absolute executable path')
    endif
    if index(s:profiles, l:profile) < 0
        return s:fail('unsupported or unset g:khan_debug_profile; supported: ' . join(s:profiles, ', '))
    endif
    if !s:plain_absolute(l:root) || !isdirectory(l:root)
        return s:fail('set g:khan_debug_source_root to a normalized absolute directory')
    endif
    if &buftype !=# '' || bufname('%') ==# '' || fnamemodify(bufname('%'), ':e') !=# 'kh'
        return s:fail('the current buffer must be a saved .kh file')
    endif
    if &modified
        return s:fail('the buffer has unsaved changes; the adapter debugs the file on disk, save first')
    endif
    let l:program = fnamemodify(bufname('%'), ':p')
    if !s:plain_absolute(l:program) || !filereadable(l:program) || resolve(l:program) !=# l:program
        return s:fail('the source path must be a plain absolute non-symlink readable file')
    endif
    if stridx(l:program, l:root . '/') != 0
        return s:fail('the source file is outside g:khan_debug_source_root')
    endif
    let l:argv = [l:exe, 'dap', '--stdio', '--language-profile', l:profile, '--source-root', l:root]
    let l:configuration = {'khan': {
                \ 'adapter': {'name': 'khan-dap', 'command': l:argv, 'cwd': l:root, 'env': {}},
                \ 'configuration': {'request': 'launch', 'program': l:program},
                \ 'breakpoints': {}}}
    augroup khan_debug
        autocmd!
        autocmd User VimspectorDebugEnded call khan_debug#ended()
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

function! khan_debug#ended() abort
    let s:active = 0
endfunction

function! khan_debug#stop() abort
    if !s:active
        return s:fail('no active Khan debug session')
    endif
    call vimspector#Reset()
    return 1
endfunction
