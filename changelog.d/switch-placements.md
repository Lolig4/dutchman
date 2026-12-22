### Assemblies
- Keep assembly grounding when a timeline placement omits its default suppression field.
- Resolve full design occurrence IDs in nested joint paths and preserve their connector frames through rotated parents.
- docs/guide.md describes nested connector placement and default suppression.
- Hold rigid group members where their occurrences place them, so a saved position that would pull a group apart is not used.
- A sub-assembly whose own bodies are saved edges only keeps their sketches and builds no solid that its components already hold.
