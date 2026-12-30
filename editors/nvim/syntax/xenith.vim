" Vim syntax file
" Language: Xenith
" Maintainer: the Xenith repository (editors/nvim/syntax/xenith.vim)
"
" Kept aligned with src/native/syntax.rs and the native compiler built-ins.

if exists("b:current_syntax")
  finish
endif

syntax case match
syntax sync minlines=50

" --- Comments -------------------------------------------------------------
syn keyword xenithTodo contained TODO FIXME NOTE HACK XXX
syn match xenithComment "#.*$" contains=xenithTodo,@Spell

" --- Keywords -------------------------------------------------------------
syn keyword xenithDeclaration let mut export const external async
syn keyword xenithDeclaration struct skipwhite nextgroup=xenithTypeDef
syn keyword xenithDeclaration enum skipwhite nextgroup=xenithTypeDef
syn keyword xenithDeclaration function fn skipwhite nextgroup=xenithFunction
" `type` is an ordinary name anywhere else.
syn match xenithDeclaration "\%(^\s*\%(export\s\+\)\?\)\@<=type\ze\s\+\u" skipwhite nextgroup=xenithTypeDef
syn match xenithTypeDef contained "\<\w\+\>"
syn match xenithFunction contained "\<\%(\w\+::\)\?\w\+\>"

syn keyword xenithConditional if else match
syn keyword xenithRepeat for while in
syn keyword xenithStatement return panic await
syn keyword xenithBranch skip stop
syn keyword xenithException try catch
syn keyword xenithInclude grab from export
syn keyword xenithConversion as

" --- Types ----------------------------------------------------------------
syn keyword xenithType i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64
syn keyword xenithType char string bytes bool list map tuple fn
" PascalCase is the convention for named structs and enums. Requiring a
" lowercase letter keeps SCREAMING_SNAKE constants out of this group.
syn match xenithUserType "\<\u\w*\l\w*\>"
syn match xenithUserConstant "\<\u[A-Z0-9_]*\>"

" A name alone on a line before a colon is a struct field. Map keys are quoted
" and so cannot match, and `let x: i32` is ruled out by the leading keyword.
syn match xenithField "^\s*\zs\w\+\ze\s*:"

" --- Literals -------------------------------------------------------------
syn keyword xenithBoolean true false
syn keyword xenithNull null

" Where two matches start at the same column Vim prefers the one defined last,
" so the float rule must come second or it would lose `1` out of `1.5`.
" A number may end with its type, as in `255u8` or `1.5f32`.
syn match xenithNumber "\<\d\+\%([iu]\%(8\|16\|32\|64\|128\)\)\?\>"
syn match xenithNumber "\<0x\x\+\%([iu]\%(8\|16\|32\|64\|128\)\)\?\>"
syn match xenithNumber "\<0b[01]\+\%([iu]\%(8\|16\|32\|64\|128\)\)\?\>"
syn match xenithFloat "\<\d\+\%(f32\|f64\)\>"
syn match xenithFloat "\<\d\+\.\d*\%(f32\|f64\)\?"

" --- Built-ins ------------------------------------------------------------
" --- Functions ------------------------------------------------------------
syn match xenithFunctionCall "\<\w\+\ze\s*("
" With its type written: `read_json<User>(...)`.
syn match xenithFunctionCall "\<\w\+\ze<[A-Za-z0-9_<>, .]*>("
syn match xenithBuiltin "\<\%(echo\|len\|map\|filter\|flat_map\|range\|find\|contains\|append\|remove\|validate\|serialize\|raw\)\>\ze\s*("
syn match xenithBuiltin "\<deserialize\>\ze[<(]"
" A field after a dot reads as a member, not a call.
syn match xenithMember "\.\zs\w\+"

" --- Strings --------------------------------------------------------------
syn match xenithEscape contained "\\[ntr\\\"'{}]"
syn match xenithEscape contained "\\."

syn region xenithString start=+"+ skip=+\\.+ end=+"+
      \ contains=xenithEscape,@Spell
" A `char` is one character or one escape between single quotes: `'a'`, `'\n'`, `'\u{1F525}'`.
syn match xenithCharacter "'\%(\\u{\x\+}\|\\.\|[^\\']\)'" contains=xenithEscape
" In `raw("...")` every character stands for itself.
syn region xenithRawString start=+\%(\%(\.\|::\)\@<!\<raw(\)\@<="+ end=+"+

" --- Operators and punctuation -------------------------------------------
syn match xenithOperator "\.\.\|++\|--\|+=\|-=\|\*=\|/=\|==\|!=\|<=\|>=\|&&\|||\|[-+*/%^<>=!?|]"
syn match xenithDelimiter "[,;:]\|::"
" Last, so the arrows win over the single-character operator rule: where two
" matches start together Vim keeps the one defined later.
syn match xenithArrow "->\|=>"

" --- Highlight links ------------------------------------------------------
hi def link xenithComment       Comment
hi def link xenithTodo          Todo

hi def link xenithDeclaration   Keyword
hi def link xenithConditional   Conditional
hi def link xenithRepeat        Repeat
hi def link xenithStatement     Statement
hi def link xenithBranch        Statement
hi def link xenithException     Exception
hi def link xenithInclude       Include
hi def link xenithConversion    Keyword

hi def link xenithType          Type
hi def link xenithUserType      Type
hi def link xenithUserConstant  Constant
hi def link xenithTypeDef       Structure
hi def link xenithField         Identifier

hi def link xenithBoolean       Boolean
hi def link xenithNull          Constant
hi def link xenithNumber        Number
hi def link xenithFloat         Float

hi def link xenithBuiltin       Function
hi def link xenithFunction      Function
hi def link xenithFunctionCall  Function
hi def link xenithMember        Identifier

hi def link xenithCharacter     Character
hi def link xenithString        String
hi def link xenithRawString     String
hi def link xenithEscape        SpecialChar

hi def link xenithArrow         Operator
hi def link xenithOperator      Operator
hi def link xenithDelimiter     Delimiter

let b:current_syntax = "xenith"
