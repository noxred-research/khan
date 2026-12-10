" Register even when :filetype was enabled before this runtime was added.
if exists('g:loaded_khan_editor') | finish | endif
let g:loaded_khan_editor = 1
call khan#setup()
