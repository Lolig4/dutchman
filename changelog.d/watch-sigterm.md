### Command line and install
- `dutchman watch` exits with code 0 when you stop it, even if an earlier file failed. A conversion the stop interrupted is tried again after a restart. `--once` still exits with code 1 when a file fails.
