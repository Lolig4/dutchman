### Docs

- Pull requests get their CI result sooner: the SolidCraft round trips, the Windows tests, and the
  other slow checks now run in the merge queue. The `ci-full` label runs them on a pull request.
- When a check fails in the merge queue, a comment on the pull request names the job and its first
  error line.
