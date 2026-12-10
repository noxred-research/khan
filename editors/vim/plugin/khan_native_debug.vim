" Explicit native-debug entry points (GDB DAP behind an allow-list guard) for Vim + Vimspector.
" Nothing runs at load time: no process, no file read, no adapter install.
if exists('g:loaded_khan_native_debug') | finish | endif
let g:loaded_khan_native_debug = 1
command! -bar KhanNativeDebugStart call khan_native_debug#start()
command! -bar KhanNativeDebugStop call khan_native_debug#stop()
