The test names use the grammars of the Itanium C++ ABI, section 5.1, and of
the rustc book's chapter on symbol mangling. Those of `inputs/grammar.in` are
written by hand or come from GCC, those of `inputs/rust.in` from rustc, for
small programs that use one construction each. Cases distinguish complete
argument names from tokens in a stream and cover packs, `decltype`,
substitutions, type encodings, both formats of Rust, and non-UTF-8
identifiers. See the man7.org c++filt(1) page for the interface. The pinned
Linux bcapture oracle supplies the outputs.
