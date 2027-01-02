### History

- A sweep path that joins the curves of several 3D sketches is mapped in the source's order,
  with each curve saved in its own sketch; the curves must meet end to start, or the sweep is
  refused by name. Targets older than SolidCraft 0.64 keep the refusal.
- A profile the source states only as a native reference that resolves to one planar face of
  the feature's input is that face, for an extrusion and for a sweep.
- An extrusion whose profile picks are parameter intervals of one 3D sketch's curves becomes a
  planar sketch of exactly those trimmed pieces when they are proven planar and closed.
