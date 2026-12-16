### Reports

- Report a result with missing faces or bodies as partial (exit code 3), and say how many are missing and from which part. This also holds for a solid that opens as an open surface, or that SolidCraft can't measure a volume for. Some files that we reported as converted before are now reported as partial. An assembly without one of its part files now says in the result line which part is missing.
- Convert the rest of a design when one solid fails the model checks, or when the voids in one solid of a SolidWorks part can't be written. The report names the solid that is left out, and the result is partial.
