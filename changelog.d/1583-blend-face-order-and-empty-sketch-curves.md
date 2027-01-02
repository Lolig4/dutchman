### History

- Unequal chamfers and two-offset fillets take their face order from the body recorded right
  after the step, so a later cut, move or trim no longer costs the history; refusals name the
  body they looked at, and the chamfer's face is also looked for a quarter of the way along
  the edge.
- A sketch line of zero length, or a circle or arc of no radius or sweep, is left out with a
  counted note instead of stopping the whole sketch; constraints that name it are dropped and
  counted, and a profile, path or axis that picks it is refused with a reason.
