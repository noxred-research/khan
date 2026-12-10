if exists('b:did_khan_ftplugin') | finish | endif
let b:did_khan_ftplugin = 1
setlocal nomodeline noswapfile noundofile expandtab shiftwidth=4 softtabstop=4 tabstop=4
setlocal commentstring=#\ %s comments=:#
command! -buffer KhanLspStart call khan#start()
command! -buffer KhanLspStop call khan#stop()
command! -buffer KhanFormat call khan#format()
command! -buffer KhanCheck call khan_check#run()
let b:undo_ftplugin = 'setlocal modeline< swapfile< undofile< expandtab< shiftwidth< softtabstop< tabstop< commentstring< comments< | delcommand KhanLspStart | delcommand KhanLspStop | delcommand KhanFormat | delcommand KhanCheck | unlet! b:did_khan_ftplugin'
