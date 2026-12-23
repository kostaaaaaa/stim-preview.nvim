if exists("b:current_syntax")
  finish
endif
syn case ignore
syn match stimGate /^\s*\zs\h\w*/
syn match stimNoise /^\s*\zs\%(DEPOLARIZE[12]\|[XYZ]_ERROR\|PAULI_CHANNEL_[12]\|HERALDED_\w*\|\%(ELSE_\)\?CORRELATED_ERROR\|E\)\ze\s*\%([(\[]\|$\)/
syn match stimMeasure /^\s*\zs\%(M[RXYZ]\{,2}\|MPP\|R[XYZ]\?\)\ze\s*\%([(\[ ]\|$\)/
syn match stimNote /^\s*\zs\%(DETECTOR\|OBSERVABLE_INCLUDE\|QUBIT_COORDS\|SHIFT_COORDS\|TICK\|MPAD\)\>/
syn match stimRepeat /^\s*\zsREPEAT\>/
syn match stimRecord /\%(rec\|sweep\)\[-\?\d\+\]/
syn match stimArgs /([^)]*)/
syn match stimComment /#.*/ contains=@Spell
hi def link stimGate Function
hi def link stimNoise WarningMsg
hi def link stimMeasure Type
hi def link stimNote PreProc
hi def link stimRepeat Repeat
hi def link stimRecord Identifier
hi def link stimArgs Number
hi def link stimComment Comment
let b:current_syntax = "stim"
