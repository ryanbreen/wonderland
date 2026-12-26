The raw case follows the byte preservation requirement. The pinned colcrt reports a multibyte input error and exits 1 on the same bytes. The filter must carry the byte through unchanged here.

The motion case holds what the manual page says of ESC 8 and ESC 9: text half a line down is put on the row beneath. The pinned colcrt drops the rest of a line after ESC 9, so its output lacks the word.
