" Explicit Khan debug-adapter entry points for Vim with Vimspector.
" Nothing here runs at load time: no process, no file read, no adapter install.
if exists('g:loaded_khan_debug') | finish | endif
let g:loaded_khan_debug = 1
command! -bar KhanDebugStart call khan_debug#start()
command! -bar KhanDebugStop call khan_debug#stop()
