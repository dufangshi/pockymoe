# Changes waiting for the next release

A pull request that changes what a user sees or does adds one file here,
`changes/<short-name>.md`. It does **not** edit the version, `Cargo.lock`'s own
package versions or `docs/runtime-release-notes.md`: `scripts/ship.py release`
writes those when the release is cut, from these files, and then deletes them.
That is why two branches never conflict on a version or on the notes.

A fragment is plain text. Each entry starts with its section and is written for
the person using the product, in the words on their screen:

```
Summary: Schedules move into the thread dock
New: **One thread dock.** Git, Isolated environments and Schedules share the
  right dock behind a single rail entry.
Changed: Commits started from the Git panel now run the repository's Git hooks.
Fixed: Checked checkboxes were invisible in several windows.
Known limits: A disk limit is not enforced where Docker has no quotas.
```

- Sections: `New`, `Changed`, `Fixed`, `Known limits`. A line that does not start
  with one continues the entry above it.
- `Summary:` is optional, one short clause without a full stop; the release
  headline joins the summaries of all fragments (or takes `ship.py --summary`).
- A change with nothing for users to read (refactoring, tests, CI) needs no fragment.
