The fixture is a constructed AArch64 ELF64 object. Its eight text bytes
carry no instructions to execute. A DWARF 5 line program maps the first
four bytes to line 7 and the rest to line 10 of /src/trace.cc. The
function has an inline call at line 30. The end address is exclusive.

The ELF layout follows the System V gABI. DWARF 5 sections 3.3, 6.2,
and 7 define the debug records. See the man7.org addr2line(1) page
for the interface. The pinned Linux bcapture oracle supplies the outputs.

`name-of-a-section` asks for a function by its name in an object with a section for each
function. Its answer is written by hand. The reference looks up the function's address without
its section, and names the function that is at this address in the first section.

The cases whose names start with `other` read files of other machines: x86 of 64 and 32
bits, and big-endian A64, or `inline.so`, which has C++ functions within functions. The
README of objdump's suite tells how they were built.
