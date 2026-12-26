### Command line and install

- Return exit code 3 instead of 0 when `dutchman convert` writes a design with missing
  linked parts, including referenced part files that were not supplied. Scripts must handle
  this partial result; the JSON fields stay unchanged, including `ok`.
