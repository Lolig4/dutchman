### History

- The volume of a recorded body with NURBS faces is now read, by quadrature over each
  face's rectangle of parameters (and over NURBS edges of planar faces), when two refinements
  agree to nine digits, so a cut or join recovered from such a body can be checked against
  it. A gear component's cut of that kind now rebuilds with the rest of its history.
