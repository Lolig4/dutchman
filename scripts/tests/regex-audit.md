# Python regular expression audit

The audit covers regular expressions in Python files under `scripts/`, including
`tests/` and `claim/`. It checks repeated groups for overlapping alternatives,
optional separators, and adjacent repetitions that consume the same characters.

The following expressions now avoid ambiguous repetition:

- Timeline failure blocks in `written-design-compare.py`: require newline delimiters
  between repeated lines, with a separate optional final line.
- Version arrays in `check-version-gates.py`: give whitespace before a closing
  bracket a single owner when an optional comma or third component is absent.
- Markdown expectations in `compare-pin-corpus.py`: remove closing heading hashes
  explicitly and split bullet names at a colon, preserving whitespace and backtick
  handling. This avoids repeated attempts to divide names and trailing whitespace.
- Workflow conditions in `test_release_window.py`: make indented continuation lines
  and blank lines disjoint. Previously, a line of six spaces could match either arm
  of a repeated alternation.

Other repeated groups use required delimiters, disjoint character classes, or bounded
repetition. Examples include occurrence paths (slash-separated integers), quoted Rust
strings (escapes versus non-backslash characters), workflow blocks (required newlines),
and the Oxford comma check (at most three space-delimited words). The raw Rust string
lexer uses a hash backreference rather than an overlapping repeated alternation.
Single wildcards and optional version components have no exponentially ambiguous
repeated group. This audit does not claim that every unanchored search is linear.

`test_regex_backtracking.py` compares the rewritten match results with the previous
expressions on short synthetic inputs, including whitespace, delimiters, and missing
terminators. Its long synthetic inputs run in a child process with a five-second
deadline, so a backtracking regression cannot hang the test process indefinitely.
The Markdown checks compare parsed results because headings and bullets now use
explicit string operations as well as regular expressions.
