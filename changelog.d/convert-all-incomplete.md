### Command line and install

- `convert-all` counts written designs with missing linked parts as incomplete and returns
  exit code 3 when no file failed, including archive and project ZIP members.
- Resuming a batch keeps unchanged incomplete results and converts an assembly again when
  a missing part appears, a used linked file changes or disappears, or search options change;
  unrelated files do not affect reuse.
