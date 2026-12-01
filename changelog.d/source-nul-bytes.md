- Write the NUL bytes in the chat tests as `\0` escapes. Four raw NUL
  bytes in `chat/tests.rs` made search tools take the file for binary and
  skip it. A test now fails on a raw NUL byte in any source file. No change
  to the library.
