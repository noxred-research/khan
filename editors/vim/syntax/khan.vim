if exists('b:current_syntax') | finish | endif
syntax keyword khanKeyword fn word module use as pub effects generic where infer foreign const let if else loop while return in inout take read mut
syntax keyword khanType i64 f64 bool u8 octets text Copy Drop
syntax match khanNumber /\<\d\+\%([.]\d\+\)\?\>/
syntax region khanString start=/b\?"/ skip=/\\./ end=/"/
syntax match khanComment /#.*/ contains=khanTodo
syntax keyword khanTodo TODO FIXME XXX contained
highlight default link khanKeyword Keyword
highlight default link khanType Type
highlight default link khanNumber Number
highlight default link khanString String
highlight default link khanComment Comment
highlight default link khanTodo Todo
let b:current_syntax = 'khan'
