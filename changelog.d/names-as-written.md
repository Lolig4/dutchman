### History

- A step that works on a piece of a split body keeps to that piece in an assembly. SolidCraft
  numbers such pieces by the ids of the features, which an assembly changes, so the step could
  take another piece and the whole part's history was then switched off.
- Where the rebuilt steps of a part do not repeat in the assembly, its history stops before the
  first that differs, and the report says so (`history/assembly-differs`).
