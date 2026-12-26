### Assemblies

- Say which SolidWorks parts saved inside an assembly could not be included, and return
  exit code 3 for the partial result.
- Convert an assembly again when it has bodies of its own and parts saved inside it that can't be
  read. Those parts are left out and named, and everything else is placed.
