### History

- A component whose bodies are not in the finished model, such as one whose geometry was
  moved to another component or one that holds only a wire, now keeps the editable history
  that its own features give, as far as the bodies the source stored confirm it. SolidCraft
  removes the bodies it rebuilds, so the converted geometry is unchanged. Its parameters
  are written with it, or alone when no feature of it can be rebuilt; a parameter that
  belongs to another component is not written twice.
