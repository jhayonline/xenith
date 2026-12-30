" Indent rules for Xenith.
"
" Brackets change the indent, and so does the one statement that an `if`, `else`,
" `while` or `for` may have as its body without braces.

if exists("b:did_indent")
  finish
endif
let b:did_indent = 1

setlocal indentexpr=GetXenithIndent()
setlocal indentkeys=0{,0},0),0],!^F,o,O,e

setlocal nolisp
setlocal nosmartindent

if exists("*GetXenithIndent")
  finish
endif

function! s:StripTrailingComment(line) abort
  " Only strip a `#` that is outside string delimiters, so a `#` inside
  " "a # b" does not truncate the line.
  let l:result = ''
  let l:quote = ''
  let l:raw = 0
  let l:index = 0
  while l:index < strlen(a:line)
    let l:char = a:line[l:index]
    if l:quote !=# ''
      if l:char ==# '\' && (l:quote ==# '"' || l:quote ==# "'") && !l:raw
        let l:result .= a:line[l:index : l:index + 1]
        let l:index += 2
        continue
      endif
      if l:char ==# l:quote
        let l:quote = ''
      endif
    elseif l:char ==# '"' || l:char ==# '`' || l:char ==# "'"
      " The last is a `char`, such as '#' or '"'.
      let l:quote = l:char
      " In `raw("...")` a backslash stands for itself.
      let l:raw = l:char ==# '"' && l:result =~# '\%(\.\|::\)\@<!\<raw($'
    elseif l:char ==# '#'
      break
    endif
    let l:result .= l:char
    let l:index += 1
  endwhile
  return substitute(l:result, '\s\+$', '', '')
endfunction

" An `if`, `else`, `while` or `for` line whose body is the next statement.
function! s:OpensStatement(line) abort
  return a:line =~# '^\s*\(}\s*\)\=\(\(else\s\+\)\=if\|while\|for\)\s*(.*)$'
        \ || a:line =~# '^\s*\(}\s*\)\=else$'
endfunction

function! GetXenithIndent() abort
  let l:current = v:lnum
  let l:previous = prevnonblank(l:current - 1)
  if l:previous == 0
    return 0
  endif

  let l:previous_text = s:StripTrailingComment(getline(l:previous))
  let l:current_text = s:StripTrailingComment(getline(l:current))
  let l:indent = indent(l:previous)

  " Opening a block indents the lines inside it.
  if l:previous_text =~# '[{[(]$'
    let l:indent += shiftwidth()
  endif

  " The statement after `if (ready)` on its own line is indented once, and the
  " line after that statement goes back to the `if`.
  if s:OpensStatement(l:previous_text)
    let l:indent += shiftwidth()
  else
    let l:before = prevnonblank(l:previous - 1)
    if l:previous_text !~# '[{[(]$'
      " Go back past every header in a row: `for (…)` then `if (…)`.
      while l:before > 0 && s:OpensStatement(s:StripTrailingComment(getline(l:before)))
        let l:indent = indent(l:before)
        let l:before = prevnonblank(l:before - 1)
      endwhile
    endif
  endif

  " A closing bracket lines up with the line that opened it.
  if l:current_text =~# '^\s*[}\])]'
    let l:indent -= shiftwidth()
  endif

  return l:indent < 0 ? 0 : l:indent
endfunction
